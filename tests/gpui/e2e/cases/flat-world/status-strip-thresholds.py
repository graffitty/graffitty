from PIL import ImageChops, ImageStat

from _camera import seen
from _pictures import crop
from _strips import look

SETUP = {"client": '[effects]\nprofile = "off"\n'}
HEADER = 30  # The title bar's height at full size, pane_header.rs HEIGHT.


def play(t):
    t.labelled_tabs("RESOURCES")
    t.set_physics(False)
    pane = t.state()["pane"]
    grid = lambda: [t.state()["panes"][str(pane)][k] for k in ("columns", "rows")]
    # Narrow enough to show both ends of its title bar at 150%.
    t.set_tiling(False)
    t.place(pane, 300, 200, 640, 400)
    t.settle()
    columns = grid()
    t.type("printf '\\033[2J\\033[H\\033[48;2;255;0;255m%60s\\033[0m\\033[4;1H'", enter=True)

    def frame():
        """The pane's top left corner and width on screen."""
        state = t.state()
        x, y, w, _ = state["rects"][f"t{pane}"]
        (left, top), (right, _) = seen(state, x, y), seen(state, x + w, y)
        return left, top, right - left

    def zoom(height):
        """Zoom until the title bar would be this high, and keep it in view."""
        left, top, width, tall = t.state()["area"]
        t.move((left + width / 2, top + tall / 2))
        factor = height / HEADER / t.state()["view"]["scale"]
        if .9 < height / HEADER < 1.1:
            t.pinch(.8)  # Leave Main View, which holds zooms that pass it.
            t.settle()
            factor = height / HEADER / t.state()["view"]["scale"]
        t.pinch(factor)
        t.settle()
        x, y, _ = frame()
        want = max(left + 6, x), max(top + 6, y)
        if height > HEADER:
            t.pan(want[0] - x, want[1] - y)
        t.settle()

    def title():
        """The painted title's letters: left, top, width, height."""
        left, top, width = frame()
        box = left + 2, top, min(150, width - 32), 28
        picture = t.capture(draw=True)
        scale = picture.width / t.state()["size"][0]
        r, g, b = crop(t, picture, box).split()
        lit = ImageChops.darker(ImageChops.darker(r, g), b).point(lambda v: 255 * (v > 160)).getbbox()
        return lit and (lit[0] / scale, lit[1] / scale, (lit[2] - lit[0]) / scale, (lit[3] - lit[1]) / scale)

    def icons():
        """The lit pixels where the hovered title bar shows its actions."""
        left, top, width = frame()
        t.move((left + width * .5, top + 6))
        t.settle()
        area = t.state()["area"]
        right = min(left + width, area[0] + area[2]) - 4
        start = max(right - 160, left + 120)
        part = crop(t, t.capture(draw=True), (start, top + 2, right - start, 24)).convert("L")
        return ImageStat.Stat(part.point(lambda v: 255 * (v > 150))).sum[0] / 255, right

    t.say("The title keeps its size on screen; only icons depend on the zoom")
    zoom(30)
    still = title()
    t.need(still, "The title is painted")
    for height in (45, 30, 20, 15.1, 14.9, 12, 8, 20, 30):
        zoom(height)
        scale = t.state()["view"]["scale"]
        t.check(abs(scale * HEADER - height) < .3, f"{height}: the zoom is {scale:.3f}")
        now = title()
        t.check(now and abs(now[3] - still[3]) <= 1 and abs(now[2] - still[2]) <= 2,
                f"{height}: the title is as large as before ({now[2]:.1f} x {now[3]:.1f} points, was {still[2]:.1f} x {still[3]:.1f})")
        # A few points from the corner, whatever the zoom.
        t.check(now[0] >= 0 and now[1] >= 0 and now[1] + now[3] < 28 and abs(now[1] - still[1]) < 3, f"{height}: it stays inside the pane's top edge")
        t.check(grid() == columns, f"{height}: the terminal keeps its size")
        hidden = height < 15
        lit, right = icons()
        hits = dict(t.state()["hits"]["headers"][f"pane-header-{pane}"])
        t.check(("split_right" not in hits) == hidden and ("chromium" not in hits) == hidden, f"{height}: the title bar {'hides' if hidden else 'shows'} its actions")
        t.check((lit < 400) == hidden, f"{height}: the icons are {'gone' if hidden else 'painted'} ({lit:.0f} lit pixels)")
        spot = right - 60, frame()[1] + 8
        if hidden:
            t.click(spot)
            t.settle()
            t.check(t.tab_panes() == [pane], f"{height}: a click where an icon was opens nothing")
        t.check((pane in look(t)) == (height < 24), f"{height}: the status strip has its own limit")
        if height in (45, 14.9, 8):
            t.shot(f"zoom-{height}")

    t.say("The title still works at each zoom")
    for height in (45, 20, 12, 8):
        zoom(height)
        view = t.state()["view"]
        left, top, width = frame()
        spot = max(left, t.state()["area"][0]) + 40, top + 12
        t.click(spot, button="right")
        t.wait(lambda: any("menu" in e.name for e in t.elements()), f"{height}: a right click opens the title's menu")
        t.keys("escape")
        t.wait(lambda: not any("context-menu" in e.name for e in t.elements()), "The menu closes", quiet=True)
        t.double_click(spot)
        t.settle()
        t.check(abs(t.state()["view"]["scale"] / view["scale"] - 1) > .02, f"{height}: a double click fits the pane")
        left, top, width = frame()
        t.double_click((max(left, t.state()["area"][0]) + 40, top + 12))
        t.settle()
        t.check(abs(t.state()["view"]["scale"] / view["scale"] - 1) < .01, f"{height}: another returns")
    for height in (20, 8):
        zoom(height)
        before, scale = t.rect(pane), t.state()["view"]["scale"]
        left, top, _ = frame()
        t.drag((left + 40, top + 12), (left + 100, top + 42))
        t.settle()
        now = t.rect(pane)
        t.check(abs(now[0] - before[0] - 60 / scale) < 3 and abs(now[1] - before[1] - 30 / scale) < 3, f"{height}: dragging the title moves the pane")
        t.place(pane, *before)
        t.settle()
    t.check(grid() == columns or t.rect(pane) is not None, "The pane is still open")
