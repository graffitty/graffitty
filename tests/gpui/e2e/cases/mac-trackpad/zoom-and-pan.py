from _pinch import SETUP, Pinch, centre, magenta, mark, world, zoom


def play(t):
    pane = t.state()["pane"]
    for path, name in (("flat-3d", "WorldFlat3D"), ("flat-2d", "WorldFlat2D")):
        world(t, path, name)
        size, shell = t.state()["panes"][str(pane)], t.pid(pane)
        mark(t)
        t.move(300, 250)
        t.pinch(.7)  # Away from Main View, which holds a zoom that passes it.
        t.settle()
        fingers = Pinch(t, centre(magenta(t)))
        t.say(f"{path}: pinch out while both fingers move")
        for _ in range(12):
            fingers.step(1.02, 4, 2)
        moved = fingers.point
        t.check(abs(moved[0] - fingers.mouse[0]) + abs(moved[1] - fingers.mouse[1]) > 50, "The zoom point has left the pointer")
        t.say("Stop magnifying, keep panning, then zoom again without lifting")
        for _ in range(10):
            fingers.step(1, -3, 2)
        resumed, scale = fingers.point, zoom(t)
        for _ in range(10):
            fingers.step(1.015)
        t.check(fingers.point == resumed and zoom(t) > scale * 1.1, "Zooming resumes around the moved point")
        for _ in range(8):
            fingers.step(1 / 1.02, -2, -3)
        fingers.steady(path)
        t.say("Lift: the next pinch starts at the pointer again")
        t.settle()
        fingers.lift()
        for _ in range(6):
            fingers.step(1.015)
        fingers.steady(f"{path}, new gesture")
        t.say("With the pointer moved to the corner, pinching reveals no title buttons")
        t.move(1, 1)
        fingers.step(1.015, 5, 3)
        fingers.step(1.015, 5, 3)
        t.settle()
        header = t.find(f"pane-header-{pane}").visible
        picture, scale = t.capture().convert("L"), t.capture().width / t.state()["size"][0]
        right = picture.crop([int(n * scale) for n in (header[0] + header[2] * .5, header[1] + 4, header[0] + header[2] - 12, header[1] + header[3] - 2)])
        low, high = right.getextrema()
        t.check(header[2] > 200 and high - low < 30, f"The split buttons stay hidden (the title bar's right half varies by {high - low} levels)")
        now = t.state()["panes"][str(pane)]
        t.check((now["columns"], now["rows"], t.pid(pane)) == (size["columns"], size["rows"], shell), "The terminal keeps its size and shell")
        t.action("FitToMainView")
        t.settle()
