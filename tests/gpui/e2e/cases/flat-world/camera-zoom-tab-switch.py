"""The typing zoom through a tab switch. `state()` names the destination's view
as soon as the switch starts, so the way there is measured in pictures. The
lens has no value to read: its blur, tint and brightness are measured too."""
import math
import time

from _camera import Film, seen
from _pictures import GREEN, MAGENTA, Spot, block, crop, edges, light, mean, off, server_held

SETUP = {"client": '''[effects.behavior]
enter_duration = 0.5
idle_after = 1.2
leave_duration = 4.0
[effects.camera]
zoom = 2.5
zoom_mode = "typing"
drift_px = 0.0
[effects.sheet]
typing_shape = "flat"
'''}
# The tint of the Mild profile, whose own zoom would win over this one.
DENSE = '''[effects.behavior]
idle_after = 2.5
leave_duration = 0.5
[effects.camera]
zoom = 1.8
zoom_mode = "typing"
tilt_limit_deg = 12.0
dof_blur_tint = "#6f5fa8"
dof_blur_tint_strength = 0.85
drift_px = 0.0
[effects.sheet]
typing_shape = "saddle"
ripple = 0.0
[effects.terminal.typing_particles]
preset = "none"
'''
ROWS = "clear; i=0; while [ $i -lt 28 ]; do printf 'DEPTH %02d ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ\\n' $i; i=$((i+1)); done"


def play(t):
    t.open_tabs(2)
    tabs = t.order()
    first, second = (t.tab_panes(tab)[0] for tab in tabs)
    for tab, color in ((1, GREEN), (0, MAGENTA)):
        t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
        t.set_world("flat-3d")
        t.type(block(4, 2, 4, 16, color), enter=True)
    t.wait(lambda: t.state()["view"]["scale"] == 1, "The camera is at rest", 20)
    t.settle(20)
    rest = {MAGENTA: Spot(t, t.capture(draw=True), MAGENTA)}

    def zoom_in():
        for _ in range(3):
            t.type("echo zoom ")
        t.wait(lambda: t.state()["view"]["scale"] > 1.8, "Typing zooms the camera in", 5)

    t.say("Type in the first tab until the camera zooms in")
    zoom_in()
    state = t.state()
    top = seen(state, *state["rects"][f"t{first}"][:2])[1]
    t.check(top >= state["area"][1] - .5, f"The title stays below the tab bar ({top - state['area'][1]:.1f} points)")
    t.shot("typing")

    t.say("Click the second tab while zoomed in")
    for _ in range(12):
        t.keys("ctrl+u")
        zoom_in()
        f = zoomed_film(t, tabs[1], [n * .05 for n in range(7)])
        widths = [Spot(t, p, GREEN) for p in f.pictures]
        widths = [s.width for s in widths if s.box and s.bright > 25]
        if sum(f.flying) >= 4 and len(widths) >= 3:
            break
        t.select_tab(0)
    t.need(sum(f.flying) >= 4 and len(widths) >= 3, "The Mac repaints often enough to judge the switch")
    t.check(t.state()["tab"] == tabs[1], "The second tab is active")
    old, new = Spot(t, f.before, MAGENTA), Spot(t, f.pictures[0], MAGENTA)
    t.need(old.box and new.box, "The first tab's block is painted before and after the click")
    zoom = old.width / rest[MAGENTA].width
    t.check(zoom > 1.8, f"The zoom is still there at the click ({zoom:.2f})")
    t.check(.93 < new.width / old.width < 1.25 and math.dist((new.x, new.y), (old.x, old.y)) < old.width * .3,
            f"The first tab leaves from its zoomed view ({new.width / old.width:.3f} of its size)")
    t.check(all(b > a * .97 for a, b in zip(widths, widths[1:])), f"It grows without going back ({', '.join('%.0f' % w for w in widths)} points)")
    t.check(all(b / a < 1.6 for a, b in zip(widths, widths[1:])), "It grows without a cut")
    # Four pictures in flight are never all alike: the camera does not freeze.
    t.check(all(off(crop(t, a, t.state()["area"]), crop(t, b, t.state()["area"])) > 1e-4 for a, b, fly in zip(f.pictures, f.pictures[1:], f.flying[1:]) if fly), "It never stops on the way")
    t.wait(lambda: t.state()["view"]["scale"] == 1, "The camera comes back to rest", 20)

    t.say("Dense text, a tilted sheet, blur and tint")
    t.relaunch(DENSE, video=True)
    for tab in (1, 0):
        t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
        t.keys("ctrl+u")
        t.run(ROWS, t.tab_panes(tabs[tab])[0], "DEPTH 27")
    x, y, w, h = t.state()["area"]
    text = x + 60, y + 80, w * .75, h * .7
    for start in (0, 1):
        label = f"To tab {2 - start}"
        t.say(f"{label} while the text is zoomed, blurred and tinted")
        def dense():
            t.select_tab(start) if t.state()["tab"] != tabs[start] else None
            t.settle(30)
            sharp = crop(t, t.capture(draw=True), text)
            t.type("printf ZOOMED")
            t.wait(lambda: t.state()["view"]["scale"] > 1.4, "Typing zooms the view", 5, quiet=True)
            # The zoom rests until `idle_after`; a picture on the way there is an older one.
            last = 0
            while abs(t.state()["view"]["scale"] - last) > 1e-4:
                last = t.state()["view"]["scale"]
                time.sleep(.1)
            return sharp
        # With the server held, the destination's terminals stay away and the
        # switch waits on its first frame, however slow the pictures are.
        dense()
        x, y = t.find(f"tab-{tabs[1 - start]}").at(.3)
        t.move((x, y))
        click = dict(x=x, y=y, button="left", clicks=1)
        full = [t.capture(draw=True)]
        with server_held(t):
            t.send(dict(type="down", **click), dict(type="up", **click))
            full += [t.capture(draw=True) for _ in range(3)]
            waiting = "tab" in t.state()["moving"]
        t.settle(30)
        t.need(waiting, "The switch is still on its first frame")
        before, one, two, three = (crop(t, p, text) for p in full)
        for name, picture in (("before", full[0]), ("first", full[1])):
            picture.convert("RGB").save(t.folder / f"to-{2 - start}-{name}.png")
            t.shots.append(f"to-{2 - start}-{name}.png")
        # The cursor is at the bottom left, so the top is out of focus.
        high, low = (edges(before.crop((0, top, before.width // 2, top + 160))) for top in (0, before.height - 160))
        t.check(high < low * .9, f"{label}: text away from the cursor is blurred ({high:.4f}, and {low:.4f} near it)")
        t.check(off(before, one) < .02, f"{label}: the first picture keeps the glyphs ({off(before, one):.4f} different)")
        t.check(math.dist(mean(before), mean(one)) / 255 < .005, f"{label}: it keeps colour and brightness ({math.dist(mean(before), mean(one)) / 255:.4f})")
        t.check(abs(edges(one) / edges(before) - 1) < .12, f"{label}: it keeps its sharpness ({edges(before):.4f} to {edges(one):.4f})")
        for n, (a, b) in enumerate(((one, two), (two, three)), 2):
            t.check(abs(edges(b) / edges(a) - 1) < .15, f"{label}: picture {n} does not sharpen or blur suddenly ({edges(a):.4f} to {edges(b):.4f})")
            t.check(math.dist(mean(a), mean(b)) / 255 < .035, f"{label}: picture {n} does not flash")
        # The landing: the same switch until a picture falls just before its end.
        best = 1, None, None
        for n in range(14):
            t.keys("ctrl+u")
            dense()
            f = zoomed_film(t, tabs[1 - start], (.36 + n * .006,))
            if f.last:
                pair = crop(t, f.pictures[-1], text), crop(t, f.landed, text)
                best = min(best, (off(*pair), *pair), key=lambda one: one[0])
                if best[0] < .012:
                    break
        # The last picture is up to half a pixel from its place: thin text then
        # differs by .025, while a picture 40 ms earlier differs by .1.
        t.need(best[0] < .03, f"{label}: a picture is taken just before the landing ({best[0]:.4f} different)")
        near, landed = best[1:]
        change = max(abs(b / a - 1) for a, b in zip(light(near), light(landed)))
        t.check(change < .015, f"{label}: the landing keeps colour and brightness ({change:.1%})")
        t.check(abs(edges(landed) / edges(near) - 1) < .12, f"{label}: the landing keeps blur ({edges(near):.4f} to {edges(landed):.4f})")
        t.keys("ctrl+u")


def zoomed_film(t, tab, moments):
    """A `Film` that starts at once, while the camera is still zoomed in."""
    settle, t.settle = t.settle, lambda *args: t.state()
    try:
        f = Film(t, tab, moments)
    finally:
        t.settle = settle
    f.end = t.settle(30)
    f.landed = t.capture(draw=True).convert("RGB")
    return f
