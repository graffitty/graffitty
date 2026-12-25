"""Push/Pull between two tabs, on the real clock. Each tab has a coloured
block, so its zoom, place and fading can be read from the pictures."""
import time

from _camera import GLIDE, STILL, Film, apart, film, seen
from _pictures import GREEN, MAGENTA, Spot, block, crop, marks, off

SETUP = {"client": STILL}
MOMENTS = [i * .06 for i in range(8)]
BLUE = 0x80, 0xbd, 0xff


def outline(picture, state, rect):
    """The share of a layout rectangle's edge drawn in blue."""
    (x, y), (right, bottom) = seen(state, *rect[:2]), seen(state, rect[0] + rect[2], rect[1] + rect[3])
    scale = picture.width / state["size"][0]
    points = [(x + (right - x) * i / 40, end) for i in range(6, 35) for end in (y, bottom)]
    points += [(end, y + (bottom - y) * i / 40) for i in range(6, 35) for end in (x, right)]
    near = [(i, j) for i in range(-4, 5) for j in range(-4, 5)]
    def blue(px, py):
        return any(b - r > 76 and b > 190 for r, _, b in (picture.getpixel((int(px * scale) + i, int(py * scale) + j)) for i, j in near))
    return sum(blue(*p) for p in points) / len(points)


def play(t):
    t.labelled_tabs("ALPHA", "BETA")
    one, two = t.order()
    middle = lambda: (lambda a: (a[0] + a[2] / 2, a[1] + a[3] / 2))(t.state()["area"])

    def switch(tab):
        if t.state()["tab"] != tab:
            t.select_tab(t.order().index(tab))
        t.settle()

    pids = {p: t.pid(int(p)) for p in t.state()["metadata"]}
    for world in ("flat-2d", "flat-3d"):
        t.say(f"{world}: two tabs with their own view, two panes each")
        for tab, row, color, zoom in ((two, 4, GREEN, .65), (one, 16, MAGENTA, .82)):
            switch(tab)
            t.set_world(world)
            t.action("FitToMainView")
            t.settle()
            if len(t.tab_panes()) == 1:
                extra = t.split(t.tab_panes()[0])
                pids[str(extra)] = t.pid(extra)
            t.type(block(row, 4, 6, 30, color), enter=True)
            t.settle()
            t.move(middle())
            t.pinch(zoom)
            t.settle()
            if tab == two:
                t.pan(130, -65)
                t.settle()
        for target, direction, label in ((two, 1, "later"), (one, -1, "earlier")):
            gone, come = (MAGENTA, GREEN) if direction > 0 else (GREEN, MAGENTA)
            t.say(f"{world}: switch to the {label} tab")
            f = film(t, target, MOMENTS, 4)
            side = t.capture()  # Where the tab bar, which never moves, ends.
            area = f.start["area"]
            for name, picture in (("before", f.before), ("first", f.pictures[0]), ("middle", f.pictures[3]), ("landed", f.landed)):
                picture.save(t.folder / f"{world}-{label}-{name}.png")
                t.shots.append(f"{world}-{label}-{name}.png")
            (x, y), (right, bottom) = seen(f.start, area[0], area[1]), seen(f.start, area[0] + area[2], area[1] + area[3])
            inside = (x + 8, y + 8, right - x - 16, bottom - y - 16)
            jump = off(crop(t, f.before, inside), crop(t, f.pictures[0], inside))
            t.check(f.flying[0] and jump < .002, f"The first moving picture shows the panes as they were ({jump:.4f} unlike)")
            # Deliberate: Main View's outline hides for the whole switch and
            # returns after it (tab_transition.rs `main_view_alpha`).
            seen_before = outline(f.before, f.start, f.start["area"])
            t.check(seen_before > .9, f"Main View is outlined before ({seen_before:.0%})")
            t.check(all(outline(p, f.end, f.end["area"]) < .5 for p, fly in zip(f.pictures, f.flying) if fly), "Its outline hides during the switch")
            t.check(outline(f.landed, f.end, f.end["area"]) > .9, "It returns after the switch")
            pane = lambda s: s["rects"][f"t{s['pane']}"]
            t.check(outline(f.pictures[0], f.start, pane(f.start)) > .9, "The selected pane keeps its outline as it leaves")

            flying = [p for p, fly in zip(f.pictures, f.flying) if fly]
            left = [Spot(t, p, gone) for p in [f.before, *flying]]
            right = [Spot(t, p, come) for p in [*flying, f.landed]]
            out, coming = [s for s in left if s.box and s.bright > 40], [s for s in right if s.box and s.bright > 40]
            t.check(len(out) > 2 and len(coming) > 2, f"Both tabs are painted on the way ({len(out)} and {len(coming)} pictures)")
            t.check(any(a.box and b.box for a, b in zip(left[1:], right)), "They cross: both are painted at once")
            grows = [b.width / a.width for a, b in zip(out, out[1:])]
            t.check(all((n > .999) if direction > 0 else (n < 1.001) for n in grows) and abs(out[-1].width / out[0].width - 1) > .15,
                    f"Leaving panes {'grow' if direction > 0 else 'shrink'} throughout ({out[0].width:.0f} to {out[-1].width:.0f} points)")
            grows = [b.width / a.width for a, b in zip(coming, coming[1:])]
            t.check(all((n > .999) if direction > 0 else (n < 1.001) for n in grows) and abs(coming[-1].width / coming[0].width - 1) > .15,
                    f"Arriving panes {'grow' if direction > 0 else 'shrink'} throughout ({coming[0].width:.0f} to {coming[-1].width:.0f} points)")
            t.check(out[0].sharp > .9 and coming[-1].sharp > .9, f"At rest both tabs are sharp ({out[0].sharp:.2f}, {coming[-1].sharp:.2f})")
            blurred = min(s.sharp for s in out[1:]), min(s.sharp for s in coming[:-1])
            t.check(max(blurred) < .6, f"On the way both are out of focus ({blurred[0]:.2f}, {blurred[1]:.2f})")
            for name, spots, still in (("Leaving", out, out[0]), ("Arriving", coming, coming[-1])):
                shape = max(abs(s.width / s.height / (still.width / still.height) - 1) for s in spots)
                t.check(shape < .08, f"{name} panes keep their shape ({shape:.1%} off at most)")
            t.check(all(b.bright <= a.bright + 3 for a, b in zip(out, out[1:])), "Leaving panes fade out")
            t.check(all(b.bright >= a.bright - 3 for a, b in zip(coming, coming[1:])), "Arriving panes fade in")
            # One clock: the two zooms always multiply to the same, and the
            # two strengths add up to one.
            both = [(a, b) for a, b in zip(left[1:], right) if a.box and b.box and min(a.bright, b.bright) > 40]
            ratios = [a.width / out[0].width / (b.width / coming[-1].width) for a, b in both]
            want = 2 ** direction
            t.check(ratios and all(abs(n / want - 1) < .12 for n in ratios), f"Both sides share one zoom ({', '.join(f'{n:.2f}' for n in ratios)}, not {want})")
            # The nearer side covers the farther one, which shows through it.
            near, far = (0, 1) if direction > 0 else (1, 0)
            fades = [(pair[near].bright / 255, pair[far].bright / 255) for pair in both]
            t.check(fades and all(abs((1 - a) ** 2 - b) < .1 for a, b in fades),
                    f"One side fades in as the other fades out ({', '.join(f'{a:.2f} over {b:.2f}' for a, b in fades)})")
            t.check(f.end["tab"] == target and not f.end["moving"], "The switch ends on the clicked tab")
            t.check(marks(crop(t, f.before, (area[0], 0, area[2], area[1] - 8)), crop(t, side, (area[0], 0, area[2], area[1] - 8))) > .5, "The tab bar stays in place")

        t.say(f"{world}: switch again before the first switch ends")
        home = t.state()
        t.select_tab(1)
        away = t.settle()
        t.select_tab(0)
        for delay in (.1, GLIDE * .65):
            switch(two)
            t.move(t.find(f"tab-{one}").at(.3))
            with t.slow_motion() as slow:
                t.press()
                t.release()
                begun = time.monotonic()
                back = t.find(f"tab-{two}").at(.3)
                time.sleep(max(0, begun + delay * slow - .03 - time.monotonic()))  # Where to interrupt.
                before = t.capture(draw=True)
                t.at = back
                t.press()
                t.release()
                after, state = t.capture(draw=True), t.state()
            t.check("tab" in state["moving"], f"After {delay:.2f} s the second switch starts")
            for name, color in (("Leaving", GREEN), ("Arriving", MAGENTA)):
                was, now = Spot(t, before, color), Spot(t, after, color)
                if was.box and was.bright > 60:
                    # The first switch moved on for a moment between the pictures.
                    t.check(now.box and abs(now.bright - was.bright) < 90 and .75 < now.width / was.width < 1.33,
                            f"{name} panes go on from where they are shown (zoom {now.width / was.width if now.box else 0:.2f}, strength {was.bright} to {now.bright if now.box else 0})")
            end = t.settle()
            t.check(end["tab"] == two and apart(end, away) < 2, "It lands on the last clicked tab's own view")
        switch(one)
        t.check(apart(t.state(), home) < 2, "The other tab keeps its view")

        t.say(f"{world}: with no tab transition")
        t.action("TabTransitionNone")
        for tab, view in ((two, away), (one, home)):
            f = Film(t, tab, (0, .05, .1))
            color, other = (GREEN, MAGENTA) if tab == two else (MAGENTA, GREEN)
            t.check(not any(f.flying) and all(Spot(t, p, color).bright == 255 and not Spot(t, p, other).box for p in f.pictures),
                    "Only the other tab is painted, at once and in full")
            t.check(apart(f.end, view) < 2, "It lands on its own view")
        t.action("TabTransitionPushPull")
        t.settle()
    t.check(all(t.pid(int(p)) == pid for p, pid in pids.items()), "Every shell is the same process")
