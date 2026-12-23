from PIL import ImageChops, ImageStat

from _camera import STILL, landing
from _pictures import crop, shift

# Touch keeps a title's icons in view without a pointer. It is a launch
# option in GPUI, so the app starts again for it.
TIMEOUT = 400
SETUP = {"client": STILL}


def added(a, b):
    """New bright marks in `b` where `a` was plain, as a share of `a`'s marks."""
    a, b = a.convert("L"), b.convert("L")
    ground = ImageStat.Stat(a).median[0]
    marks = ImageStat.Stat(a.point(lambda v: 255 * (v > ground + 64))).sum[0] / 255
    new = ImageChops.multiply(a.point(lambda v: 255 * (v < ground + 25)), b.point(lambda v: 255 * (v > ground + 64)))
    return ImageStat.Stat(new).sum[0] / 255 / max(marks, 20)


def play(t):
    t.open_tabs(2)
    tabs = t.order()
    for tab in tabs:
        if t.state()["tab"] != tab:
            t.select_tab(tabs.index(tab))
        t.set_world("flat-2d")
        t.split(t.tab_panes()[0])
    for presentation in ("desktop", "touch"):
        if presentation == "touch":
            t.args = [*t.args, "--touch-controls"]
            t.relaunch(video=True)
        for index in (1, 0):
            if t.state()["tab"] != tabs[index]:
                t.select_tab(index)
            x, y, w, h = t.state()["area"]
            t.move((x + w / 2, y + h * .8))
            t.pinch(.24 / t.state()["view"]["scale"])
            t.settle()

        def headers(state):
            """Every title bar on screen, with room above for its fixed size."""
            view, area = state["view"], state["area"]
            boxes = {}
            for pane in t.tab_panes(state["tab"]):
                x, y, w, h = state["rects"][f"t{pane}"]
                boxes[pane] = (view["x"] + (x - area[0]) * view["scale"], area[1] + view["y"] + (y - area[1]) * view["scale"], w * view["scale"], 24)
            return boxes

        for index in (1, 0):
            t.say(f"{presentation.capitalize()}: switch to tab {index + 1}")
            def arrived(f):
                # A title that changes on landing never matches, and fails below.
                pairs = [(crop(t, f.landed, box), crop(t, f.pictures[-1], box)) for box in headers(f.end).values()]
                return all(shift(b, a)[0] == (0, 0) and max(added(a, b), added(b, a)) < .15 for a, b in pairs)

            f = landing(t, tabs[index], (0, .2), arrived)
            t.check(f.flying[0], "The switch is animated")
            t.check(f.end["view"]["scale"] < .3, "The tab arrives zoomed out")
            for name, picture in (("before", f.before), ("first", f.pictures[0]), ("last", f.pictures[-1]), ("landed", f.landed)):
                picture.save(t.folder / f"{presentation}-{index + 1}-{name}.png")
                t.shots.append(f"{presentation}-{index + 1}-{name}.png")
            for state, still, moving, when in ((f.start, f.before, f.pictures[0], "leaving"), (f.end, f.landed, f.pictures[-1], "arriving")):
                for pane, box in headers(state).items():
                    a, b = crop(t, still, box), crop(t, moving, box)
                    more, less = added(a, b), added(b, a)
                    t.check(more < .15 and less < .15, f"The {when} title of t{pane} neither gains nor loses an icon ({more:.0%} new, {less:.0%} gone)")
            # Its icons fade with the pane, so look at one the pane would show.
            t.check(all(ImageStat.Stat(crop(t, f.landed, box)).extrema[0][1] > 150 for box in headers(f.end).values()), "Every arrived title is readable")
