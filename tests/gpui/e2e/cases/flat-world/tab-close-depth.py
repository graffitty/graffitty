"""Closing tabs in depth. The switch's own clock, zoom and fades are checked in
tab-transition.py. Bistro is in bistro-world/tab-close-depth.py."""
import math
import os
import time

from _camera import Film
from _pictures import GREEN, MAGENTA, Spot, block, crop, edges, from_here

TIMEOUT = 400
DENSE = "clear; i=0; while [ $i -lt 15 ]; do echo 'DEPTH OF FIELD ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789'; i=$((i+1)); done"
MOMENTS = tuple(n * .05 for n in range(8))


def sizes(t, film, color):
    found = [Spot(t, p, color) for p, fly in zip(film.pictures, film.flying) if fly]
    return [s.width for s in found if s.box and s.bright > 30]


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def play(t, bistro=False):
    def close(world):
        """Close the selected middle tab of three; its panes must fly away."""
        t.say(f"{world}: close the selected middle tab")
        while len(t.order()) < 3:
            count = len(t.order())
            t.keys("cmd+t")
            t.wait(lambda: len(t.order()) > count, "Another tab opens", quiet=True)
        order = t.order()
        for i in (0, 2, 1):
            t.select_tab(i) if t.state()["tab"] != order[i] else None
            t.set_world(world) if world != "bistro" else t.state()["world"] == world or t.menu("Bistro")
            t.set_tiling(True)
            t.action("FitToMainView") if abs(t.state()["view"]["scale"] - 1) > .01 else None
            t.settle(30)
            # A pane from an earlier part may still show the other colour.
            for n, pane in enumerate(t.tab_panes()):
                t.settle(30)  # Typing zooms in, which moves the title bars.
                t.type_into(pane, "clear" if n else block(6, 10, 6, 30, MAGENTA if i == 1 else GREEN))
        shell = t.pid(t.tab_panes(order[1])[0])
        t.move(t.find(f"close-tab-{order[1]}").at())
        t.settle(30)
        before = Spot(t, t.capture(draw=True), MAGENTA)
        seen = []
        with t.slow_motion() as slow:
            t.press()
            t.release()
            t.wait(lambda: t.state()["moving"] or len(t.order()) == 2, "The close begins", quiet=True)
            begun = time.monotonic()
            while time.monotonic() - begun < 1.5 * slow:
                seen.append(t.capture(draw=True, shrink=2))
                if not t.state()["moving"] and len(t.order()) == 2:
                    break
        shown = seen[len(seen) // 2]
        shown.convert("RGB").save(t.folder / f"{world}-close.png")
        t.shots.append(f"{world}-close.png")
        seen = [(Spot(t, p, MAGENTA), Spot(t, p, GREEN)) for p in seen]
        t.check(t.order() == [order[0], order[2]], "Only that tab is gone")
        leaving = [a for a, _ in seen if a.box and a.bright > 12 and abs(a.width / before.width - 1) > .01]
        both = [1 for a, b in seen if a.box and b.box and a.bright > 12 and b.bright > 12]
        t.check(len(leaving) >= 2, f"Its panes fly away ({len(leaving)} pictures)")
        t.check(both, "The other tab arrives at the same time")
        t.settle(30)
        picture = t.capture(draw=True)
        picture.convert("RGB").save(t.folder / f"{world}-closed.png")
        t.shots.append(f"{world}-closed.png")
        # Bistro has small lamps in these colours.
        left, shown = Spot(t, picture, MAGENTA).weight / before.weight, Spot(t, picture, GREEN).weight / before.weight
        t.check(left < .02 and shown > .5, f"The other tab is there alone ({left:.1%} of the closed one, {shown:.0%} of its size)")
        t.soon(lambda: not alive(shell), "The closed tab's shell is gone")

    def dense_close():
        t.say("flat-3d: Ctrl+D in the last tab keeps its text in focus")
        t.open_tabs(3)
        for i in (0, 1, 2):
            t.select_tab(i) if t.state()["tab"] != t.order()[i] else None
            t.set_world("flat-3d")
        t.run(DENSE, expect="DEPTH OF FIELD")
        t.settle(30)
        x, y, w, h = t.state()["area"]
        text = x + 20, y + 40, w * .5, h * .4
        ratios = []
        t.type(" ")
        t.keys("backspace")
        time.sleep(.5)  # The lens is at its strongest while typing goes on.
        before = t.capture(draw=True)
        base, count = edges(crop(t, before, text)), len(t.order())
        with t.slow_motion(20) as slow:
            t.keys("ctrl+d")
            moving = []
            t.wait(lambda: moving.append(t.state()["moving"]) or "tab" in moving[-1] or len(t.order()) < count, "Ctrl+D closes the tab")
            begun, flies = time.monotonic(), "tab" in moving[-1] or "tab" in t.state()["moving"]
            t.check(flies, "It closes in depth, not with a cut")
            for moment in (0, 1 / 60) if flies else ():
                time.sleep(max(0, begun + moment * slow - time.monotonic()))
                picture = t.capture(draw=True)
                ratios.append(edges(crop(t, picture, text)) / base)
                picture.convert("RGB").save(t.folder / f"ctrl-d-{len(ratios)}.png")
                t.shots.append(f"ctrl-d-{len(ratios)}.png")
        t.wait(lambda: len(t.order()) == count - 1, "The tab is gone")
        t.need(base > .005, f"The text is readable before ({base:.4f})")
        # Without a flight there is no leaving text: that failed above.
        ratios = ratios or [0, 0]
        t.check(ratios[0] > .55, f"The leaving text stays in focus at first ({ratios[0]:.2f} of its sharpness)")
        t.check(ratios[1] > .55, f"It loses focus gradually ({ratios[1]:.2f} after 1/60 s)")
        t.settle(30)
        t.check(t.state()["tab"] in t.order(), "Another tab is open")

    def depth(world):
        t.say(f"{world}: the direction follows the displayed order")
        t.open_tabs(3)
        for i, color in ((0, MAGENTA), (1, GREEN), (2, GREEN)):
            t.select_tab(i) if t.state()["tab"] != t.order()[i] else None
            t.set_world(world)
            t.set_physics(False)
            first = t.tab_panes()[0]
            if len(t.tab_panes()) < 2:
                t.split(first)
            t.set_tiling(False)
            x, y, w, h = t.state()["area"]
            from_here(t)
            for n, pane in enumerate(t.tab_panes()):
                t.place(pane, x + 60 + n * 390, y + 90 + n * 95, 360, 250)
            t.settle(30)
            t.type_into(first, block(3, 6, 5, 20, color))
            t.move((x + w / 2, y + h / 2))
            t.pinch(.75 + i * .12)
            t.pan(-i * 40, -i * 15)
            t.settle(30)
        old = t.order()
        x0, y0 = t.find(f"tab-{old[2]}").at(.3)
        t.drag((x0, y0), t.find(f"tab-{old[1]}").at(.1))
        t.wait(lambda: t.order() == [old[0], old[2], old[1]], "The last tab moves to the middle")
        t.select_tab(0)
        t.settle(30)
        for label, tab, origin, grows in (("to a later tab", 2, 0, True), ("to an earlier tab", 0, 2, False)):
            colors = (MAGENTA, GREEN) if grows else (GREEN, MAGENTA)
            for _ in range(12):
                f = Film(t, t.order()[tab], MOMENTS)
                away, near = sizes(t, f, colors[0]), sizes(t, f, colors[1])
                if len(away) >= 3 and len(near) >= 3:
                    break
                t.select_tab(origin)
            t.need(len(away) >= 3 and len(near) >= 3, "The Mac repaints often enough to judge the switch")
            t.check(away[-1] > away[0] if grows else away[-1] < away[0], f"{label}: the old panes {'grow' if grows else 'shrink'} ({away[0]:.0f} to {away[-1]:.0f} points)")
            t.check(near[-1] > near[0] if grows else near[-1] < near[0], f"{label}: so do the new ones ({near[0]:.0f} to {near[-1]:.0f} points)")
            f.pictures[3].save(t.folder / f"{world}-{'later' if grows else 'earlier'}.png")
            t.shots.append(f"{world}-{'later' if grows else 'earlier'}.png")

        t.say(f"{world}: turn back before the switch ends")
        home = t.settle(30)
        rest = Spot(t, t.capture(draw=True), MAGENTA)
        t.move(t.find(f"tab-{t.order()[2]}").at(.3))
        t.click(t.find(f"tab-{t.order()[2]}").at(.3))
        t.wait(lambda: "tab" in t.state()["moving"], "The switch is on its way", quiet=True)
        t.click(t.find(f"tab-{t.order()[0]}").at(.3))
        t.check("tab" in t.state()["moving"], "The first tab is chosen again on the way")
        t.settle(30)
        now = Spot(t, t.capture(draw=True), MAGENTA)
        t.check(t.state()["tab"] == home["tab"] and t.state()["view"] == home["view"], "The first tab is open with its view")
        t.check(now.box and math.dist((now.x, now.y), (rest.x, rest.y)) < .5 and not Spot(t, t.capture(draw=True), GREEN).box, "Only its panes are painted, where they were")
        t.type("echo LIVE_$((40+2))", enter=True)
        t.soon(lambda: "LIVE_42" in t.text(t.state()["pane"]), "Its terminal is live")

        t.say(f"{world}: close a tab that is not selected")
        home, gone = t.settle(30), t.order()[2]
        t.move(t.find(f"tab-{gone}").at(.5))
        t.settle(30)
        t.click(t.find(f"close-tab-{gone}").at())
        flew = False
        until = time.monotonic() + 5
        while gone in t.order() and time.monotonic() < until:
            flew = flew or "tab" in t.state()["moving"]
        t.check(gone not in t.order(), "The tab is gone")
        flew = flew or "tab" in t.state()["moving"]
        end = t.settle(30)
        t.check(not flew, "Nothing flies")
        t.check((end["tab"], end["pane"], end["view"]) == (home["tab"], home["pane"], home["view"]), "The selected pane and the view stay as they were")

    if bistro:
        t.open_bistro()
        return close("bistro")
    dense_close()
    for world in ("flat-3d", "flat-2d"):
        close(world)
        depth(world)
        close(world)
