"""The Main View border and the focused pane's border stay on the edges of the
3D sheet while typing tilts it."""
from _camera import seen

SETUP = {"client": '''[effects.behavior]
idle_after = 20.0
[effects.camera]
zoom = 1.0
zoom_mode = "typing"
tilt_limit_deg = 16.0
drift_px = 0.0
dof_blur_amount = 0.0
[effects.sheet]
ripple = 0.0
[effects.lighting]
strength = 0.0
[effects.terminal.typing_particles]
preset = "none"
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''}


def near(picture, scale, point, off, blue):
    """Whether a blue line is drawn within `off` pixels of a point."""
    px, py = (int(n * scale) for n in point)
    return any(blue(picture.getpixel((a, b))) for a in range(px - off, px + off + 1) for b in range(py - off, py + off + 1)
               if 0 <= a < picture.width and 0 <= b < picture.height)


def share(t, picture, state, rect, place, off=5):
    """The share of a rectangle's edge, placed by `place`, that has a blue line."""
    x, y, w, h = rect
    points = [(x + w * i / 40, end) for i in range(2, 39) for end in (y, y + h)]
    points += [(end, y + h * i / 40) for i in range(2, 39) for end in (x, x + w)]
    scale, picture = picture.width / state["size"][0], picture.convert("RGB")
    blue = lambda c: c[2] > 90 and c[2] > c[0] + 25
    return sum(near(picture, scale, place(*p), off, blue) for p in points) / len(points)


def play(t):
    pane = t.state()["pane"]
    t.set_world("flat-3d")
    t.set_physics(False)
    t.set_tiling(False)
    x, y, w, h = t.state()["area"]
    t.place(pane, x + w * .18, y + h * .25, w * .55, h * .5)
    t.settle(30)
    t.say("Zoom out until both borders show")
    t.move(x + w / 2, y + h / 2)
    t.pinch(.62)
    rest = t.settle(30)
    t.shot("rest")

    t.say("Type: the sheet tilts")
    t.type("printf BORDER_TILT")
    lean = lambda s: abs(seen(s, x, y)[0] - seen(s, x, y + h)[0]) + abs(seen(s, x, y)[1] - seen(s, x + w, y)[1])
    t.wait(lambda: lean(t.state()) > 6, "The sheet's edges lean while typing", 8)
    last = []
    t.wait(lambda: last.append(lean(t.state())) or len(last) > 8 and max(last[-8:]) - min(last[-8:]) < .02, "The tilt comes to rest", 10, quiet=True)
    picture, state = t.shot("tilted"), t.state()
    t.check(state["wall"] != rest["wall"], f"The camera moved ({lean(state):.1f} points of lean)")
    for name, rect in (("Main View", state["area"]), ("focused pane", t.rect(pane))):
        found = share(t, picture, state, rect, lambda a, b: seen(state, a, b))
        t.check(found > .97, f"The {name} border is on all four tilted edges ({found:.0%})")
        straight = share(t, picture, state, rect, lambda a, b: seen({**state, "wall": None}, a, b))
        t.check(straight < .9, f"It is not where a flat sheet would have it ({straight:.0%})")
