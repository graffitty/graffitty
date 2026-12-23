
from PIL import Image, ImageChops, ImageStat

from _camera import STILL, Film, seen
from _pictures import GREEN, MAGENTA, Spot, crop

SETUP = {"client": STILL}


def play(t):
    t.open_tabs(2)
    tabs = t.order()
    pane = t.tab_panes(tabs[0])[0]
    t.select_tab(0)

    def frame():
        state = t.state()
        x, y, w, h = state["rects"][f"t{pane}"]
        (left, top), (right, bottom) = seen(state, x, y), seen(state, x + w, y + h)
        return left, top, right - left, bottom - top

    def zoom(scale):
        left, top, width, height = t.state()["area"]
        t.move((left + width / 2, top + height / 2))
        t.pinch(scale / t.state()["view"]["scale"])
        t.settle()

    for world in ("flat-3d", "flat-2d"):
        t.say(f"{world}: a full-screen program with coloured top and bottom lines")
        t.set_world(world)
        t.action("FitToMainView") if t.state()["view"]["scale"] != 1 else None
        t.settle()
        look = t.state()["panes"][str(pane)]
        grid = look["columns"], look["rows"]
        t.type(f"printf '\\033[0m\\033[?1049h\\033[2J\\033[{grid[1]};1H\\033[48;2;0;255;0mBOTTOM_STATUS_VISIBLE\\033[0m\\033[1;1H\\033[48;2;255;0;255m%40s\\033[2;1H%40s\\033[0m\\033[3;1H'; read x; printf '\\033[?1049l'", enter=True)
        t.wait(lambda: "BOTTOM_STATUS_VISIBLE" in t.text(pane), "The program draws its status line")
        t.settle()
        places, first = {}, None
        for step, scale in enumerate((1, .7, .4, .25, 1)):
            if step:
                t.action("FitToMainView") if scale == 1 else zoom(scale)
                t.settle()
            picture, (left, top, width, height) = t.shot(f"{world}-{step}"), frame()
            scale = t.state()["view"]["scale"]
            look = t.state()["panes"][str(pane)]
            t.check((look["columns"], look["rows"]) == grid, f"{scale:.2f}: the terminal keeps its size")
            bottom = Spot(t, picture, GREEN)
            t.need(bottom.box, f"{scale:.2f}: the bottom line is painted")
            # Its place in the pane, at full size.
            now = [(bottom.x - left) / scale, (bottom.y - top) / scale, bottom.width / scale, bottom.height / scale]
            places.setdefault("bottom", now)
            off = max(abs(a - b) for a, b in zip(now, places["bottom"]))
            t.check(off < 1.5 / scale, f"{scale:.2f}: the bottom line neither moves nor shrinks in its pane ({off * scale:.2f} points off)")
            # How bright each point row of the two top lines is, down the pane.
            # The title's band is translucent: it dims the rows it covers
            # (pane_header.rs `title_band`).
            band = crop(t, picture, (left + 120 * scale, top, 200 * scale, 90 * scale))
            r, g, b = band.split()
            glow = ImageChops.subtract(ImageChops.darker(r, b), g).convert("F").resize((1, 90), Image.BOX).get_flattened_data()
            lines = [i for i, v in enumerate(glow) if v > 40]
            t.need(lines, f"{scale:.2f}: the top rows are painted")
            dimmed = [i for i in lines[2:-2] if glow[i] < 200]
            first = first or lines
            t.check(abs(lines[0] - first[0]) < 1.5 / scale and abs(lines[-1] - first[-1]) < 1.5 / scale, f"{scale:.2f}: the top rows stay where they are ({lines[0]} to {lines[-1]}, was {first[0]} to {first[-1]})")
            t.check(len(dimmed) >= 8 if scale < .5 else not dimmed or scale < .9, f"{scale:.2f}: the title {'covers upper rows' if scale < .5 else 'has its own room'} ({len(dimmed)} of {len(lines)} points dimmed)")
        t.check(not dimmed, "Zooming back in uncovers the top rows")

        t.say(f"{world}: panes stay out of the tab bar")
        t.set_tiling(False)
        x, y, w, h = t.state()["area"]
        zoom(1.3)
        t.pan(0, -160)
        t.settle()
        bar = x, 0, w, y - 1
        pictures = []
        for color in ("255;0;255", "0;255;0"):
            t.keys("enter")
            t.type(f"printf '\\033[48;2;{color}m\\033[2J\\033[H'", enter=True)
            t.wait(lambda: Spot(t, t.capture(), color, (x, y, w, h)).weight > 1e5, "The whole pane is coloured", quiet=True)
            t.settle()
            t.move((x + w / 2, y + h - 40))
            t.settle()
            pictures.append(t.capture())
        a, b = (crop(t, p, bar) for p in pictures)
        t.check(ImageChops.difference(a, b).convert("L").point(lambda v: 255 * (v > 25)).getbbox() is None, "No pane pixel shows in the tab bar")
        t.check(all(Spot(t, p, c, (x, y, w, 60)).box for p, c in zip(pictures, (MAGENTA, GREEN))), "The pane is painted right below it")
        t.set_tiling(True)
        t.action("FitToMainView")
        t.settle()

    t.say("The title stays above the terminal as a tab switch starts")
    t.type("printf '\\033]0;TITLEMASK\\007\\033[42m\\033[2J\\033[H'; read x", enter=True)
    t.wait(lambda: any("TITLEMASK" in n for n in t.titles()), "The program sets the title")
    for world in ("flat-2d", "flat-3d"):
        t.set_world(world)
        zoom(.25)
        left, top, width, height = frame()
        def letters(picture):
            """Bright title pixels lower than the title bar's own height."""
            part = crop(t, picture, (left + 2, top + 30 * .25 + 1, min(110, width), 26 - 30 * .25)).convert("L")
            return ImageStat.Stat(part.point(lambda v: 255 * (v > 200))).sum[0] / 255
        f = Film(t, tabs[1], (0,))
        live, flying = letters(f.before), letters(f.pictures[0])
        f.pictures[0].save(t.folder / f"{world}-leaving.png")
        t.shots.append(f"{world}-leaving.png")
        t.check(f.flying[0], f"{world}: the switch is animated")
        t.check(live > 20 and flying >= live * .9, f"{world}: the title stays in front ({flying:.0f} of {live:.0f} pixels)")
        t.select_tab(0)
        t.action("FitToMainView")
        t.settle()
