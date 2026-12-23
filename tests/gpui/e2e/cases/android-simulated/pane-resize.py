import time

from _touch import TOUCH, Finger, bring, calm, grid, main_view, no_physics, released, same_view, split, straight, tiling

SETUP = TOUCH


def play(t):
    a = t.state()["pane"]
    no_physics(t)
    b = split(t, a)
    tiling(t, False)
    rect = lambda pane: t.state()["rects"][f"t{pane}"]
    resizing = lambda: "drag" in t.state()["moving"]
    size_b = grid(t, b)
    t.say("Give one pane three sizes")
    for columns, rows in ((55, 16), (92, 30), (65, 20)):
        pane = t.state()["metadata"][str(a)]
        metrics, (left, top, right, bottom) = pane["font_metrics"], pane["content_insets"]
        x, y = rect(a)[:2]
        t.place(a, x, y, columns * metrics["width"] + left + right, rows * metrics["height"] + top + bottom)
        t.wait(lambda: grid(t, a) == (columns, rows), f"Its terminal becomes {columns} by {rows}")
        t.check(grid(t, b) == size_b, "The other terminal keeps its size")
    calm(t)  # The view moves with a resized pane: a tap would miss.
    main_view(t)
    t.tap(t.find(f"pane-header-{a}").at(.15))
    t.wait(lambda: t.state()["pane"] == a, "A tap on its title focuses it")
    straight(t, "printf 'SIZE_%s\\n' RETAINED")
    t.wait(lambda: "SIZE_RETAINED" in t.text(a), "Typing reaches it", 30)

    t.say("Drag every edge and corner from outside the pane")
    x, y, w, h = rect(b)
    t.place(b, x + 3000, y + 3000, w, h)
    size_b = grid(t, b)
    base = 200, 160, 480, 300
    names = {-1: ("left", "top"), 1: ("right", "bottom")}
    for scale in (.7, 1.1):
        for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)):
            name = " ".join(filter(None, (dy and names[dy][1], dx and names[dx][0]))) + f" at {scale}x"
            t.place(a, *base)
            edge = base[0] + base[2] * (1 + dx) / 2, base[1] + base[3] * (1 + dy) / 2
            bring(t, edge, scale)
            before, view = rect(a), t.state()
            sx, sy = t.on_sheet(*edge)
            # The status strip may stand on the middle of the edge, and dragging it moves the pane.
            tags = [strip["box"] for strip in t.state()["strips"] if strip["pane"] == f"t{a}"]
            if dy and not dx:
                sx = next(x for x in (sx, sx + 80, sx - 80) if all(not left - 15 < x < left + width + 15 for left, _, width, _ in tags))
            finger = Finger(t, (sx + dx * 26, sy + dy * 26)).by(dx * 14, dy * 14, .1)
            t.wait(resizing, f"A touch outside the {name} edge starts a resize", 2, quiet=True)
            finger.by(dx * 34, dy * 34).lift()
            t.wait(lambda: not resizing() and rect(a) != before, "The release ends it", 5, quiet=True)
            after = t.settle()
            now = rect(a)
            grew = [now[2] - before[2], now[3] - before[3]]
            wanted = all(g > 20 if way else abs(g) < 2 for g, way in zip(grew, (dx, dy)))
            t.check(wanted, f"The {name} edge changes only what was dragged ({grew[0]:.0f}, {grew[1]:.0f})")
            far = lambda r: (r[0] + r[2] * (1 - dx) / 2, r[1] + r[3] * (1 - dy) / 2)
            t.check(max(abs(p - q) for p, q in zip(far(before), far(now))) < 2, "The opposite edge stays put")
            t.check(same_view(view, after) and grid(t, b) == size_b, "The view and the other terminal do not change")

    t.say("A second finger cancels a resize")
    before = rect(a)
    x, y = t.on_sheet(before[0] + before[2], before[1] + before[3])
    first = Finger(t, (x + 26, y + 26)).by(30, 30)
    t.wait(resizing, "The corner is being resized", 2)
    second = Finger(t, (x - 74, y + 26), 2)
    t.soon(lambda: not resizing(), "The second finger ends the resize")
    first.lift()
    second.lift()
    t.settle()
    t.check(all(abs(p - q) < .5 for p, q in zip(rect(a), before)), "The pane has its size back")

    window = lambda pane: next(w for w in t.tab_layout()["windows"] if w["key"] == f"t{pane}")
    for tiled in (False, True):
        t.say("Resize a pane across the Main area's edge" + (", beside a tile" if tiled else ""))
        left, top, width, height = t.state()["area"]
        t.place(b, left + width / 2, top + height / 2, 480, 300)
        t.place(a, left - 160, top + 100, 480, 300)
        # Only a drag puts a pane outside the managed layout.
        bring(t, (left + 80, top + 150), 1.)
        title = t.find(f"pane-header-{a}").at(.5)
        Finger(t, title).by(-100, 0).lift()
        t.wait(lambda: window(a)["stashed"], "Dragging it out leaves the managed layout")
        t.settle()
        pane = rect(a)
        if tiled:
            tiling(t, True)
        grip = pane[0] + pane[2] - 2, pane[1] + pane[3] / 2
        bring(t, grip, .8 if tiled else 1.)
        t.check(window(a)["stashed"], "The pane is still outside the managed layout")
        before, neighbour, tiles, view = rect(a), rect(b), t.tab_layout()["tiles"], t.state()
        finger = Finger(t, t.on_sheet(*grip)).by(14, 0, .1)
        t.soon(resizing, "A touch just inside its right edge starts a resize", 2)
        # Android draws a fast finger a little ahead of where it is, so end slowly.
        finger.by(48, 0).by(2, 0)
        time.sleep(.5)  # A busy phone paints the last movement late.
        held = rect(a)
        t.check(held[:2] == before[:2] and held[2] > before[2] + 40 and abs(held[3] - before[3]) < .5, "Only the grabbed edge moves")
        t.check(held[0] + held[2] / 2 > left, "The pane's centre crosses into the Main area")
        finger.lift()
        t.wait(lambda: not resizing(), "The release ends it", 2, quiet=True)
        after = t.settle()
        kept = window(a)
        grew = kept["rect"][2] - held[2]
        t.check(all(abs(p - q) < .5 for p, q in zip(kept["rect"], held)), f"The pane keeps that size ({grew:+.1f} wide after the release)")
        t.check(kept["stashed"], "It stays outside the layout")
        t.check(rect(b) == neighbour and t.tab_layout()["tiles"] == tiles, "The neighbour and the saved tiles do not change")
        t.check(same_view(view, after), "The view does not move")
    tiling(t, False)

    t.say("Drag the divider between two tiles")
    left, top, width, height = t.state()["area"]
    t.settle()
    t.place(b, left + width / 2 + 60, top + 380, 480, 300)
    t.place(a, left + 60, top + 60, 480, 300)
    main_view(t)
    t.settle()
    # A pane brought back into Main View becomes its first tile (docs/everyday-use/workspaces.md).
    Finger(t, t.find(f"pane-header-{a}").at(.5)).by(40, 20).lift()
    t.wait(lambda: t.tab_layout()["enabled"] and not window(a)["stashed"], "Dragging the pane back into the Main area tiles it")
    t.settle()
    b = split(t, a)
    t.settle(30)
    bring(t, (left + width / 2, top + height / 2), .7)
    (ax, ay, aw, ah), (bx, by, bw, bh) = first, second = sorted((rect(a), rect(b)))
    across = abs(ax - bx) > 5
    at = ((ax + aw + bx) / 2, ay + ah / 2) if across else (ax + aw / 2, (ay + ah + by) / 2)
    way = (1, 0) if across else (0, 1)
    x, y = t.on_sheet(*at)
    before = rect(a)
    finger = Finger(t, (x + way[0] * 20, y + way[1] * 20)).by(way[0] * 14, way[1] * 14, .1)
    t.wait(resizing, "A touch 20 points beside the divider takes hold of it", 2)
    finger.by(way[0] * 46, way[1] * 46).lift()
    t.wait(lambda: rect(a) != before and not resizing(), "Dragging it resizes the tiles")
    t.settle()
    t.check(t.tab_layout()["enabled"] and not window(a)["graph_floating"] and not window(a)["stashed"], "Both panes stay tiled")
    released(t, a)
