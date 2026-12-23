from _camera import Film, seen
from _pictures import crop, edges
from _strips import gap, look, owner, strips

EFFECTS = '''[effects.behavior]
idle_after = 6.0
leave_duration = 0.5
[effects.camera]
zoom = 1.6
zoom_mode = "typing"
tilt_limit_deg = 16.0
drift_px = 0.0
dof_blur_amount = {}
[effects.sheet]
ripple = 0.0
[effects.terminal.typing_particles]
preset = "none"
'''
SETUP = {"client": EFFECTS.format(.4)}


def play(t):
    t.set_physics(False)
    pane = t.state()["pane"]
    middle = lambda: (lambda a: (a[0] + a[2] / 2, a[1] + a[3] / 2))(t.state()["area"])

    def zoom_out(world, scale=.45):
        t.set_world(world)
        # Typing zooms the view until idle_after has passed.
        if resting:
            t.wait(lambda: t.state()["view"]["scale"] <= 1.0001, "The typing zoom ends", 20, quiet=True)
        t.action("FitToMainView") if t.state()["view"]["scale"] < .99 else None
        t.settle(30)
        t.move(middle())
        t.pinch(scale)
        resting.update(t.settle(30))

    def typed():
        """Type until the camera has zoomed in and rests there."""
        t.type("printf status-strip-camera")
        still = [t.state()["view"]["scale"]]
        # The camera of Flat 3D leans too, so its middle is not at 1.6 itself.
        t.wait(lambda: still.append(t.state()["view"]["scale"]) or still[-1] / rest_scale() > 1.3 and len(still) > 8 and max(still[-8:]) - min(still[-8:]) < 1e-3,
               "Typing zooms the camera in", 5)

    def rest_scale():
        return resting["view"]["scale"]

    def text(picture, box):
        """How sharp the strip's own text is, whatever its size."""
        x, y, w, h = box
        return edges(crop(t, picture, (x + 4, y + 4, w - 8, h - 8)))

    blurred, resting = {}, {}
    for world in ("flat-3d", "flat-2d"):
        t.say(f"{world}: zoom out until the strip appears")
        zoom_out(world)
        found = look(t)
        t.need(pane in found, "The pane has a status strip")
        rest, box = t.state(), found[pane][0]
        t.check(gap(box, owner(rest, pane)) > -1 and box[2] > 40 and box[3] > 40, "It is outside the terminal, at a readable size")
        t.shot(f"{world}-rest")
        # Where the strip is on the sheet.
        view, area = rest["view"], rest["area"]
        sheet = [(box[0] - view["x"]) / view["scale"] + area[0], (box[1] - area[1] - view["y"]) / view["scale"] + area[1],
                 box[2] / view["scale"], box[3] / view["scale"]]

        def painted(state):
            """The strip's corners if it is fixed to the sheet."""
            x, y, w, h = sheet
            return [seen(state, x + w * u, y + h * v) for u, v in ((0, 0), (1, 0), (0, 1), (1, 1))]

        t.say(f"{world}: type; the strip moves with its pane")
        typed()
        picture, state = t.shot(f"{world}-typing"), t.state()
        found = strips(t, picture, state)
        t.need(pane in found, "The strip stays while typing")
        corners = painted(state)
        want = [min(x for x, _ in corners), min(y for _, y in corners), max(x for x, _ in corners), max(y for _, y in corners)]
        x, y, w, h = found[pane][0]
        off = max(abs(a - b) for a, b in zip((x, y, x + w, y + h), want))
        t.check(off < 5, f"It keeps its place and size on the sheet ({off:.1f} points off)")
        t.check(max(abs(a - b) for a, b in zip((x, y), box)) > 10, "It moves on screen with the camera")
        if world == "flat-3d":
            lean = corners[2][0] - corners[0][0]
            t.check(abs(lean) > .2, f"It tilts with the sheet ({lean:.1f} points from top to bottom)")
        blurred[world] = text(picture, found[pane][0])
        t.check(found[pane][1] > .9, "It stays fully visible")

        t.say(f"{world}: Main View hides it, even while typing")
        t.type("x")
        t.action("FitToMainView")
        t.wait(lambda: abs(t.state()["view"]["scale"] - 1) < 1e-3 and not t.state()["moving"], "Main View is reached")
        t.shot(f"{world}-main")
        t.check(pane not in (found := look(t)), f"No strip in Main View ({found})")
        t.keys("ctrl+u")

        t.say(f"{world}: another zoom and place")
        zoom_out(world, .55)
        t.pan(90, 40)
        t.settle(30)
        found, state = look(t), t.state()
        t.need(pane in found, "The strip is there")
        now = found[pane][0]
        t.check(abs(now[2] / box[2] - 1) < .1 and abs(now[3] / box[3] - 1) < .1, f"It keeps a readable size ({now[2]:.0f} x {now[3]:.0f}, was {box[2]:.0f} x {box[3]:.0f} points)")
        t.check(gap(now, owner(state, pane)) > -1, "It stays outside the terminal")

    t.say("Switch tabs: the strip leaves at the size it had")
    if t.state()["view"]["scale"] > .5:
        t.move(middle())
        t.pinch(.45 / t.state()["view"]["scale"])
    here = t.settle(30)
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2, "A second tab opens")
    t.settle(30)
    t.select_tab(0)
    before = look(t)
    f = Film(t, t.order()[1], (0,))
    # The first picture still shows the first tab as it was.
    after = strips(t, f.pictures[0], here)
    t.need(pane in before and pane in after, "The strip is painted before and after the click")
    off = max(abs(a - b) for a, b in zip(before[pane][0], after[pane][0]))
    t.check(off < 2, f"Its place and size stay as the tab leaves ({off:.1f} points off)")

    t.say("The same view without depth of field")
    t.relaunch(EFFECTS.format(0.0), video=True)
    t.select_tab(0) if t.state()["pane"] != pane else None
    zoom_out("flat-3d")
    t.keys("ctrl+u")
    typed()
    picture = t.shot("flat-3d-typing-sharp")
    found = strips(t, picture, t.state())
    t.need(pane in found, "The strip is there")
    sharp = text(picture, found[pane][0])
    t.check(blurred["flat-3d"] < sharp * .95, f"Depth of field blurs the strip in Flat 3D ({blurred['flat-3d']:.4f} against {sharp:.4f} without)")
