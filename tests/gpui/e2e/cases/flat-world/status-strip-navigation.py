"""Status strips while the camera moves. That the placement solver does not run
again on the way is internal; what it would show, a strip that ends elsewhere
or remembers a passing place, is checked here. Pictures show where the strips
are at rest; on the way they are followed frame by frame as painted."""
from _pictures import GREEN, MAGENTA, block
from _strips import apart, gap, look, motion, owner, painted, side

TIMEOUT = 400
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    t.set_physics(False)
    first = t.state()["pane"]
    second = t.split(first)
    area = t.state()["area"]
    middle = area[0] + area[2] / 2, area[1] + area[3] / 2

    def paint():
        """Setup: a coloured block in each pane; a resized shell clears it."""
        for pane, color in ((first, GREEN), (second, MAGENTA)):
            t.type_into(pane, block(6, 10, 8, 30, color))
        t.settle()

    def follow(label, act, fades, end=None, again=None):
        """The strips on the way: `fades` if they come or go. `again` goes back
        to the start; by default it is the same action."""
        for _ in range(20):
            before, origin = look(t), {p: owner(t.state(), p) for p in (first, second)}
            taken = motion(t, act)
            if sum(moving for _, moving, _ in taken) >= 6:
                break
            t.settle()
            (again or act)()  # The Mac stalled, so go back and watch it again.
            t.settle()
        else:
            t.need(False, f"{label}: the Mac repaints often enough to judge the motion")
        rest = {p: strip for p, strip in painted(t.settle()).items() if strip[1] > .05}
        final = look(t)
        frames = [(at, painted(state), {p: owner(state, p) for p in (first, second)}, moving) for at, moving, state in taken]
        on_way = [f for f in frames if f[3]]
        rested = max((apart({p: before[p]}, {p: frames[0][1].get(p, before[p])}) for p in before), default=0)
        t.check(before.keys() == {p for p, (_, strength) in frames[0][1].items() if strength > .05} and rested < 1.5, f"{label}: the picture shows the strips as painted ({rested:.2f} points off)")
        # In the first moving frame, a strip is off by its pane's own way at most.
        _, start, moved, _ = on_way[1] if on_way[0][0] == 0 else on_way[0]
        off = max((max(abs(a - b) for a, b in zip(before[p][0], start[p][0])) - max(abs(m - n) for m, n in zip(moved[p], origin[p])) for p in before if p in start), default=0)
        t.check(before.keys() <= start.keys() and off < 6, f"{label}: the strips start from where they are ({max(off, 0):.1f} points off)")
        clear = min((gap(box, panes[p]) for _, found, panes, *_ in frames for p, (box, _) in found.items() if p in panes), default=0)
        t.check(clear > -2, f"{label}: no strip covers its own pane ({clear:.1f} points clear)")
        steps, fade = [0], [0]
        for (a, one, panes, *_), (b, two, *_) in zip(frames, frames[1:]):
            for p in one.keys() & two.keys() & panes.keys():
                size = (panes[p][2] ** 2 + panes[p][3] ** 2) ** .5
                passed = b - a + 1 / 60  # A frame is seen up to one refresh late.
                steps.append(max(abs(m - n) for m, n in zip(one[p][0][:2], two[p][0][:2])) / size / passed)
                fade.append(abs(one[p][1] - two[p][1]) / passed)
        # The limits of the original case, for each hundredth of a second.
        t.check(max(steps) < 18 and max(fade) < 13, f"{label}: they move and fade without a jump ({max(steps):.1f} pane sizes and {max(fade):.1f} strengths a second at most)")
        last = {p: strip for p, strip in frames[-1][1].items() if strip[1] > .05}
        t.check(apart(last, rest) < 1, f"{label}: they stay where the motion ends ({apart(last, rest):.2f} points off)")
        t.check(apart(final, rest) < 1.5, f"{label}: the picture agrees ({apart(final, rest):.2f} points off)")
        if fades:
            t.check(any(.05 < strength < .95 for _, found, *_ in on_way for _, strength in found.values()), f"{label}: they fade")
        if end is not None:
            t.check(apart(final, end) < 1.5, f"{label}: they are where they were before ({apart(final, end):.2f} points off)")
        return frames, final

    for world in ("flat-3d", "flat-2d"):
        t.say(f"{world}: zoom out until the strips appear")
        t.set_world(world)
        t.click(t.find(f"pane-header-{second}").at(.3))
        t.action("FitToMainView") if t.state()["view"]["scale"] < .99 else None
        t.settle()
        t.check(not look(t), "Main View shows no strips")
        t.move(middle)
        t.pinch(.35 / t.state()["view"]["scale"])
        t.settle()
        paint()
        home = look(t)
        t.shot(f"{world}-overview")
        t.need(set(home) == {first, second}, "Each pane has a status strip")
        t.check(all(gap(box, owner(t.state(), p)) > -2 for p, (box, _) in home.items()), "They are outside their panes")

        t.say(f"{world}: to Main View and back")
        main = lambda: t.action("FitToMainView")
        _, there = follow("Enter Main View", main, True)
        t.check(not there, "Main View hides every strip")
        follow("Leave Main View", main, True, home)
        t.say(f"{world}: fit a pane and return")
        fit = lambda: t.action("FitToPane")
        follow("Fit the pane", fit, False)
        follow("Return from the pane", fit, False, home)

        t.say(f"{world}: turn back on the way to Main View")
        def turn():
            for _ in range(20):
                main()
                t.capture(draw=True)
                t.capture(draw=True)
                if "fit" in t.state()["moving"]:
                    break
                t.settle()
                main()  # Over already on a busy Mac: go back and try again.
                t.settle()
            t.check("fit" in t.state()["moving"], "Turn back: the view is on its way")
            main()
        motion(t, turn)
        t.settle()
        t.check(apart(look(t), home) < 1.5, f"Turn back: the strips are where they were ({apart(look(t), home):.2f} points off)")

        t.say(f"{world}: a strip has to change sides")
        # Fitting a pane taller than the screen leaves room only beside it.
        t.set_tiling(False)
        t.place(first, area[0], area[1], area[2] * .45, area[3])
        t.place(second, area[0] + area[2] * .5, area[1], area[2] * .45, area[3] * 1.7)
        t.settle()
        paint()
        # At the right edge of the screen, no strip fits on that side.
        def to_edge():
            x, _, w, _ = owner(t.state(), second)
            t.move(middle)
            t.pan(area[0] + area[2] - 12 - x - w, 0)
            t.settle()

        def from_above():
            """Back at the edge with the strip on its first side: a strip that
            was hidden in Main View is placed afresh."""
            fit()
            t.settle()
            main()
            t.settle()
            t.move(middle)
            t.pinch(.35 / t.state()["view"]["scale"])
            t.settle()
            to_edge()
            t.need(side(look(t)[second][0], owner(t.state(), second)) == old, "The strip is on its first side again")
        to_edge()
        edge = look(t)
        t.shot(f"{world}-edge")
        t.need(second in edge, "The tall pane has a strip")
        old = side(edge[second][0], owner(t.state(), second))
        frames, final = follow("Change sides", fit, False, again=from_above)
        new = side(final[second][0], owner(t.state(), second))
        t.check(new != old, f"The strip goes from the {old} side to the {new} side")
        t.shot(f"{world}-other-side")
        # The strip may stay on its new side: only hidden strips keep their old place.
        follow("Return to the edge", fit, False)
        t.set_tiling(True)
        t.settle()

        t.say(f"{world}: zoom by hand on the way")
        t.move(middle)
        for _ in range(20):
            main()
            t.capture(draw=True)
            if "fit" in t.state()["moving"]:
                break
            t.settle()
            main()
            t.settle()
        t.check("fit" in t.state()["moving"], "The view is on its way")
        t.pinch(.8)
        state = t.settle()
        t.check(not state["moving"], "The pinch takes over")
        scale = state["view"]["scale"]
        t.pinch(.35 / scale)
        t.settle()
        found = look(t)
        t.shot(f"{world}-again")
        t.check(set(found) == {first, second} and all(gap(box, owner(t.state(), p)) > -2 and strength > .75 for p, (box, strength) in found.items()),
                "Strips are placed as usual again")
        main()
        t.settle()
