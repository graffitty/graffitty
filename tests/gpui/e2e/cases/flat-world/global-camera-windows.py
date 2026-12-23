import math

from _camera import seen, watch
from _pictures import crop, off, shift, steep

SETUP = {"client": '[effects.camera]\nzoom_mode = "typing"\nzoom = 1.15\n[effects.sheet]\nripple = 0.0\n[effects.terminal.typing_particles]\npreset = "none"\n[effects.terminal.typing_pane_zoom]\nscale = 1.0\n'}


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO")
    alpha, bravo = (t.tab_panes(tab)[0] for tab in t.order())
    for tab in (1, 0):
        t.select_tab(tab) if t.state()["tab"] != t.order()[tab] else None
        t.set_world("flat-3d")
        t.set_physics(False)
        t.set_tiling(False)
    t.settle(30)
    t.say("Merge BRAVO into ALPHA")
    t.select_tab(1)
    target = t.order()[0]
    t.move(t.find(f"tab-{t.order()[1]}").at(.3))
    t.press()
    t.move(t.find(f"tab-{target}").at(.5), seconds=.4)
    t.wait(lambda: (t.state()["view"] or {}).get("tab") == target, "ALPHA's content shows")
    x, y, w, h = t.state()["area"]
    t.move((x + w * .7, y + h * .5), seconds=.4)
    t.settle(30)
    t.release()
    t.wait(lambda: len(t.order()) == 1 and len(t.tab_panes()) == 2, "Both panes are in one tab")
    t.settle(30)
    t.set_tiling(False)
    width, tall = w * .34, h * .6
    left = x + (w - 2 * width - 24) / 2
    t.place(alpha, left, y + 24, width, tall)
    t.place(bravo, left + width + 24, y + 24, width, tall)
    t.settle(30)

    def corner(state, pane):
        return seen(state, *state["rects"][f"t{pane}"][:2])

    # Every light has faded and the camera is back when nothing moves any more.
    t.wait(lambda: (t.state()["view"] or {}).get("scale") == 1, "The camera is at rest", 30)
    rest, before = t.settle(30), t.shot("rest")
    body = lambda state, pane: (lambda r: (*seen(state, r[0] + 8, r[1] + 36), r[2] * .6, 200))(state["rects"][f"t{pane}"])
    t.say("Type in BRAVO: the whole workspace zooms toward it")
    t.click(t.find(f"terminal-surface-{bravo}").at())
    zooms, bar = [], crop(t, t.capture(), (x, 0, w, y - 2))
    for i in range(5):
        t.type("echo bravo", enter=True)
        zooms.append(t.state()["view"]["scale"])
    t.wait(lambda: abs(t.state()["view"]["scale"] - 1.15) < .03, "The camera zooms to 1.15")
    state = t.state()
    t.check(state["pane"] == bravo and "bravo" in t.text(bravo), "BRAVO has the keyboard")
    moved = math.dist(corner(state, alpha), corner(rest, alpha))
    t.check(moved > 20, f"ALPHA moves with the one camera ({moved:.0f} points)")
    boxes = [t.box(pane)[2] / rest["rects"][f"t{pane}"][2] for pane in (alpha, bravo)]
    t.check(abs(boxes[0] / boxes[1] - 1) < .01 and boxes[0] > 1.1, f"Both panes scale alike ({boxes[0]:.3f} and {boxes[1]:.3f})")
    grid = state["wall"]["grid"]
    # The angle at which the sheet's edges converge tells how far it leans.
    top, bottom = math.dist(grid[0][0], grid[0][8]), math.dist(grid[8][0], grid[8][8])
    t.check(abs(top / bottom - 1) < .25, f"The view leans gently (edges {top:.0f} and {bottom:.0f} points)")
    t.shot("typing")
    picture = t.capture()
    now = crop(t, picture, (x, 0, w, y - 2))
    t.check(shift(bar, now)[0] == (0, 0) and off(bar, now) < .005, f"The tab bar never moves ({shift(bar, now)[0]} pixels, {off(bar, now):.4f} unlike)")
    zoomed = steep(crop(t, picture, body(t.state(), bravo)))

    t.say("Click ALPHA while zoomed: the camera glides to it")
    t.type("echo more", enter=True)
    ax, ay, aw, ah = t.find(f"terminal-surface-{alpha}").visible
    t.need(aw > 40, "Part of ALPHA is on screen")

    def act():
        t.click((ax + aw * .6, ay + ah / 2))
        t.type("echo alpha", enter=True)

    f = watch(t, act, lambda: (t.click(t.find(f"terminal-surface-{bravo}").at()), t.type("echo again", enter=True)))
    # The typing camera eases for enter_duration, not the tab switch's time.
    f.smooth("To ALPHA's cursor", .3)
    t.check(t.state()["pane"] == alpha and "echo alpha" in t.text(alpha) and "echo alpha" not in t.text(bravo), "The typed text appears in ALPHA only")

    t.say("Stop typing, then pinch over the empty background")
    t.wait(lambda: (t.state()["view"] or {}).get("scale") == 1, "The camera returns", 30)
    still = t.settle(30)
    sharp = steep(crop(t, t.capture(), body(still, bravo)))
    t.check(zoomed > sharp * .6 > .3, f"The text around the cursor stayed sharp while zoomed (steps of {zoomed:.2f}, {sharp:.2f} at rest)")
    t.move((x + w / 2, y + h * .93))
    gap = math.dist(corner(t.state(), alpha), corner(t.state(), bravo))
    t.pinch(.8)
    t.settle(30)
    away = math.dist(corner(t.state(), alpha), corner(t.state(), bravo))
    t.check(abs(away / gap - .8) < .04, f"The whole scene zooms ({away / gap:.2f})")
    t.pinch(1.25)
    t.settle(30)
    end = t.state()
    away = max(math.dist(corner(end, p), corner(rest, p)) for p in (alpha, bravo))
    t.check(away < .5, f"Both windows are back where they were ({away:.2f} points off)")
    t.check(end["rects"] == rest["rects"], "Nobody moved the panes")
    after = t.shot("rest-again")
    for pane in (alpha, bravo):
        x0, y0, w0, h0 = t.box(pane)
        foot = (x0 + w0 * .3, y0 + h0 - 60, w0 * .6, 50)
        a, b = (crop(t, p, foot).resize((1, 1)).getpixel((0, 0)) for p in (before, after))
        t.check(max(abs(m - n) for m, n in zip(a, b)) < 4, f"t{pane} is lit as before")
