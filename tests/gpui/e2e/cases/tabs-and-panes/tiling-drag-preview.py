INCOMING, TILE = (0x80, 0xbd, 0xff), (0xa5, 0xd9, 0xc5)


def play(t):
    settle = lambda: t.settle(30)  # The camera eases back slowly after a layout change.
    first = t.state()["pane"]
    tab = t.state()["tab"]
    layout = lambda which=tab: t.state()["layout"]["layout"]["tabs"][str(which)]
    stashed = lambda pane: next(w["stashed"] for w in layout()["windows"] if w["key"] == f"t{pane}")

    def split(pane):
        before = t.tab_panes()
        t.header(pane, "split_right")
        t.wait(lambda: len(t.tab_panes()) == len(before) + 1 and t.state()["ready"], "A pane opens", quiet=True)
        return settle()["pane"]

    def lift(pane):
        t.move(t.find(f"pane-header-{pane}").at(.2))
        t.press()

    def lands_as_previewed(picture, moved, tiles):
        """The outlines drawn before the release are where the panes are after it."""
        settle()
        rects = t.state()["rects"]
        for pane in tiles:
            color = INCOMING if pane in moved else TILE
            share = t.outlined(picture, rects[f"t{pane}"], color)
            t.check(share > .8, f"t{pane} lands where its outline was drawn ({share:.0%} of its edge)")
        now = t.capture()
        t.check(all(t.outlined(now, rects[f"t{pane}"], color) < .1 for pane in tiles for color in (INCOMING, TILE)),
                "Releasing clears the preview")

    t.menu("Floating Pane Physics")  # Off: exact places, with no pushing.
    second = split(first)
    third = split(second)
    original, before = layout()["tiles"], t.state()["rects"]
    boxes = {p: t.find(f"pane-{p}").bounds for p in (first, second)}
    grid = {p: t.state()["panes"][str(p)] for p in (first, second)}
    x, y, w, h = before[f"t{first}"]
    bottom = t.on_sheet(x + w * .5, y + h - 40)
    column = (w * 3 + 8) / 2  # Two columns remain once the third pane is lifted.
    half = [x, y + (h + 8) / 2, column, (h - 8) / 2]
    side = [x, y, w, h]  # A column of its own, before the first pane.
    blue = lambda rect, picture=None: t.outlined(picture or t.capture(), rect, INCOMING)

    t.say("Hold the drag over the bottom edge: every resulting tile is previewed")
    lift(third)
    t.move(bottom, seconds=.6)
    t.soon(lambda: blue(half) > .8, "A blue outline shows the lower half of the first pane before release")
    t.shot("bottom-preview")
    t.check(layout()["tiles"] == original, "Hovering leaves the split tree alone")
    t.check(all(t.find(f"pane-{p}").bounds == boxes[p] and t.state()["panes"][str(p)]["columns"] == grid[p]["columns"]
                and t.state()["panes"][str(p)]["rows"] == grid[p]["rows"] for p in boxes), "The other panes and their terminals keep their sizes")
    t.move(t.on_sheet(x + 30, y + h * .5), seconds=.4)
    t.soon(lambda: blue(side) > .8 and blue(half) < .6, "Another edge changes the proposal")
    t.shot("left-preview")
    t.say("Escape cancels the preview")
    t.keys("escape")
    t.release()
    settle()
    t.check(blue(half) < .1 and blue(side) < .1 and layout()["tiles"] == original and t.state()["rects"] == before,
            "The preview goes and the layout is as before")
    t.say("Repeat and release: the preview becomes the layout")
    lift(third)
    t.move(bottom, seconds=.6)
    t.soon(lambda: blue(half) > .8, "The preview is shown again")
    picture = t.capture()
    t.release()
    t.wait(lambda: layout()["tiles"] != original, "Releasing changes the layout")
    lands_as_previewed(picture, [third], [first, second, third])

    t.say("Bring a pane from another tab; see the merge before release")
    t.open_tabs(2)
    settle()
    incoming, other = t.state()["pane"], t.state()["tab"]
    lift(incoming)
    t.move(t.find(f"tab-slot-{tab}").at(), seconds=.6)
    t.wait(lambda: t.state()["tab"] == tab, "Holding over the first tab opens it", 3)
    t.wait(lambda: (t.state()["view"] or {}).get("tab") == tab, "It is painted", quiet=True)
    box = t.state()["rects"][f"t{second}"]
    t.move(t.on_sheet(box[0] + box[2] * .5, box[1] + box[3] - 40), seconds=.6)
    lower = [box[0], box[1] + (box[3] + 8) / 2, box[2], (box[3] - 8) / 2]
    t.soon(lambda: blue(lower) > .8, "The merge has a preview")
    t.check(incoming in t.tab_panes(other) and incoming not in t.tab_panes(tab), "Hovering does not move the pane")
    picture = t.shot("pane-merge-preview")
    t.release()
    t.wait(lambda: incoming in t.tab_panes(tab), "Releasing moves it into the shown tab")
    lands_as_previewed(picture, [incoming], [first, second, third, incoming])

    t.say("Overview: preview a stash before release")
    t.action("Overview")
    settle()
    tiles = [p for p in t.tab_panes(tab) if p != incoming]
    ax, ay, aw, ah = t.state()["area"]
    lift(incoming)
    grab = [a - b for a, b in zip(t.at, t.find(f"pane-{incoming}").bounds)]
    outside = t.on_sheet(ax + aw + 160, ay + ah * .3)
    t.move(outside, seconds=.8)
    now = t.state()["rects"]
    t.soon(lambda: all(t.outlined(t.capture(), now[f"t{p}"], TILE) < .3 for p in tiles), "Outside the main area no tile is highlighted")
    t.check(not stashed(incoming), "Hovering leaves it a tile")
    t.shot("stash-preview")
    t.release()
    t.wait(lambda: stashed(incoming), "Releasing stashes it")
    settle()
    box = t.find(f"pane-{incoming}").bounds
    t.check(max(abs(box[0] - outside[0] + grab[0]), abs(box[1] - outside[1] + grab[1])) < 3, "It stays where it was dropped")
    t.check(sorted(keys(layout()["tiles"])) == sorted(f"t{p}" for p in tiles), "The other tiles fill the main area")

    t.say("Drag a whole tab: both its panes are previewed together")
    t.action("FitToMainView")
    settle()
    t.open_tabs(2)
    settle()
    left = t.state()["pane"]
    right = split(left)
    source = t.state()["tab"]
    t.move(t.find(f"tab-{source}").at(.3))
    t.press()
    t.move(t.find(f"tab-slot-{tab}").at(), seconds=.6)
    t.wait(lambda: t.state()["tab"] == tab, "Holding over the first tab opens it", 3)
    x, y, w, h = t.state()["area"]
    t.move((x + w * .5, y + h * .5), seconds=.6)
    t.check(len(t.order()) == 2, "Hovering keeps both tabs")
    picture = t.shot("tab-merge-preview")
    t.release()
    t.wait(lambda: len(t.order()) == 1, "Releasing merges the whole tab")
    lands_as_previewed(picture, [left, right], [int(k[1:]) for k in keys(layout()["tiles"])])
    t.check({left, right} <= set(t.tab_panes(tab)), "Both panes are in the tab")


def keys(tree):
    return [tree["pane"]] if "pane" in tree else [k for child in tree["children"] for k in keys(child)]
