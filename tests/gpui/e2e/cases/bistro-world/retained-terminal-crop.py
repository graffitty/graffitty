"""A terminal laid out for a bigger window shows whole in a smaller one, keeps its
place on the wall, and never blinks while tabs and worlds change."""
import math
import time

from PIL import ImageChops

from _bistro import enter

SETUP = {"client": '[terminal]\ncursor_blink = "off"\n'}
TIMEOUT = 600
# Blocks of colour in the corners of the terminal's grid.
CORNERS = {"left top": (255, 0, 255), "right top": (0, 255, 255), "left bottom": (255, 255, 0), "right bottom": (0, 255, 0)}
FILL = r"""
import os, sys, time
size = os.get_terminal_size()
colors = [(255, 0, 255), (0, 255, 255), (255, 255, 0), (0, 255, 0)]
out = ["\033[?7l\033[?25l\033[2J"]
for row in range(1, size.lines + 1):
    out.append(f"\033[{row};1H{row:03d} " + ("0123456789" * 40)[:size.columns - 4])
for color, row, column, label in zip(colors, (1, 1, size.lines, size.lines), (1, size.columns - 3) * 2, ("LEFT_TOP", "RIGHT_TOP", "LEFT_BOTTOM", "RIGHT_BOTTOM")):
    out.append(f"\033[{row};{column + 5 if column == 1 else column - len(label) - 1}H{label}\033[{row};{column}H\033[48;2;{color[0]};{color[1]};{color[2]}m    \033[0m")
sys.stdout.write("".join(out))
sys.stdout.flush()
time.sleep(9999)
"""


def corners(t, pane):
    """The middle of each corner's block in the window, and its size in points."""
    box = t.find(f"terminal-surface-{pane}").visible
    picture = t.pixels(t.capture(), box)
    scale, data = picture.width / box[2], picture.load()
    found = {}
    for name, color in CORNERS.items():
        points = [(x, y) for y in range(picture.height) for x in range(0, picture.width, 2)
                  if all(abs(a - b) < 60 for a, b in zip(data[x, y], color))]
        if points:
            xs, ys = [box[0] + p[0] / scale for p in points], [box[1] + p[1] / scale for p in points]
            found[name] = (sum(xs) / len(xs), sum(ys) / len(ys), max(xs) - min(xs), max(ys) - min(ys))
    return found


def ink(t, picture, boxes):
    """How many near-white pixels, as of text, each box in the window has."""
    counts = []
    for box in boxes:
        part = t.pixels(picture, box)
        darkest = ImageChops.darker(ImageChops.darker(*part.split()[:2]), part.split()[2])
        counts.append(sum(darkest.histogram()[205:]))
    return counts


def boxes(t, pane):
    """The lower half of the pane's text, and its title."""
    x, y, w, h = t.find(f"terminal-surface-{pane}").visible
    return (x, y + h * .5, w, h * .5), t.find(f"pane-header-{pane}").visible


def bistro(t):
    if t.state()["world"] != "bistro":
        t.menu("Bistro")
    t.wait(lambda: t.state()["world"] == "bistro" and t.state()["ready"] and t.state()["camera"], "Bistro is back", 60)
    t.settle(40)


def play(t):
    script = t.home / "fill.py"
    script.write_text(FILL)
    enter(t)
    t.open_tabs(11)
    t.settle(40)
    pane = t.state()["pane"]
    tabs, pid = t.order(), t.pid(pane)
    grid = lambda: tuple(t.state()["panes"][str(pane)][k] for k in ("columns", "rows"))
    retained, rect = grid(), t.rect(pane)

    t.say("Fill a terminal to its corners, visit Flat, and follow the server's layout in a small window")
    t.type(f"python3 {script}", enter=True)
    t.wait(lambda: len(corners(t, pane)) == 4, "The numbered rows reach all four corners")
    t.set_world("flat-3d")
    t.settle(20)
    bistro(t)
    full = t.state()
    t.shot("full")
    t.action("MainViewSizeFollowServer")

    def whole(label):
        """The whole grid is on screen, none of it cut off or covered."""
        x, y, w, h = t.find(f"terminal-surface-{pane}").bounds
        cell, line = w / retained[0], h / retained[1]
        # A title keeps its size when the view is small, so it may lie over the
        # top rows (pane_header.rs, `header_scale`), which show through it.
        title = t.find(f"pane-header-{pane}").bounds
        covered = max(0, title[1] + title[3] - y)
        spots, picture = corners(t, pane), t.capture().convert("RGB")
        scale, lost = picture.width / t.state()["size"][0], []
        for name in CORNERS:
            clear = line - (covered if "top" in name else 0)
            found = spots.get(name, (0, 0, 0, 0))
            if clear > 2 and (found[2] < cell * 4 * .85 or found[3] < clear - line * .15 - 1):
                lost.append((name, found))
            if "bottom" in name:
                continue
            at = x + (cell * 2 if "left" in name else w - cell * 2), y + line * .4
            pixel = picture.getpixel(tuple(round(n * scale) for n in at))
            if max(pixel) - min(pixel) < 40:
                lost.append((name, pixel))
        t.check(not lost, f"{label}: all four corners show{f' ({lost})' if lost else ''}")
        width, height = t.state()["size"]
        t.check(x >= -1 and y >= -1 and x + w <= width + 1 and y + h <= height + 1, f"{label}: the terminal lies inside the window")
        t.check(grid() == retained and t.rect(pane) == rect and t.pid(pane) == pid, f"{label}: the grid, the pane and its shell are the same")

    def attached(label):
        """The camera and the piece of wall across the window are as authored."""
        now = t.state()
        a, b = full["camera"], now["camera"]
        t.check(math.dist(a["eye"], b["eye"]) < .001 and math.dist(a["forward"], b["forward"]) < .001, f"{label}: the camera has not moved")
        across = [math.tan(s["camera"]["lens"] / 2) * s["size"][0] / s["size"][1] for s in (full, now)]
        t.check(abs(across[1] / across[0] - 1) < .002, f"{label}: the window is as wide on the wall as before ({across[0]:.4f}, {across[1]:.4f})")

    for size in ((1000, 640), (700, 700), (800, 500)):
        t.ask("resize", width=size[0], height=size[1])
        t.wait(lambda: t.state()["size"] == list(size), "The window is smaller", quiet=True)
        t.settle(40)
        whole(f"{size[0]} x {size[1]}")
        attached(f"{size[0]} x {size[1]}")
        t.shot(f"small-{size[0]}")

    t.say("Fill three tabs with text")
    panes = [t.tab_panes(tab)[0] for tab in tabs[:3]]
    for tab in range(3):
        t.select_tab(tab)
        t.type(f"printf '\\033]2;TITLE {tab + 1} STAYS VISIBLE\\007'; clear; for i in $(seq 40); do echo HANDOFF VISIBILITY $i ABCDEFGHIJKLMNOPQRSTUVWXYZ; done", enter=True)
        t.wait(lambda: t.text(panes[tab]).count("HANDOFF VISIBILITY") >= 25, f"Tab {tab + 1} is full")
        t.settle(20)
    t.move((400, 300))

    def handoff(label, target, act):
        """Film `act` until its tab has landed and 8 more pictures are drawn."""
        film = []
        with t.slow_motion():
            act()
            begun = time.monotonic()
            while sum(not s["moving"] and s["tab"] == tabs[target] for s, _ in film) < 8:
                t.need(time.monotonic() - begun < 30, f"{label}: the switch ends")
                film.append((t.state(), t.capture(draw=True)))
        t.settle(20)
        text, title = ink(t, t.capture(draw=True), boxes(t, panes[target]))
        t.need(text > 500 and title > 20, f"{label}: the settled tab shows text and a title ({text}, {title})")
        counts = [(bool(s["moving"]), *(n / m for n, m in zip(ink(t, p, boxes(t, panes[target])), (text, title)))) for s, p in film]
        landed = [c[1:] for c in counts if not c[0]]
        t.check(min(c[0] for c in landed) >= .7, f"{label}: the text never blinks once it lands")
        t.check(min(c[1] for c in landed) >= .7, f"{label}: the title never blinks once it lands")
        t.check(min(n for c in [c for c in counts if c[0]][-3:] for n in c[1:]) >= .7, f"{label}: both are there just before it lands")

    t.say("Change tab, and change again before the first arrives")
    handoff("One switch", 0, lambda: t.click(t.find(f"tab-{tabs[0]}").at(.3)))
    t.shot("handoff")

    def interrupt():
        t.click(t.find(f"tab-{tabs[1]}").at(.3))
        t.wait(lambda: t.state()["tab"] == tabs[1] and "tab" in t.state()["moving"], "The first switch is on its way")
        t.click(t.find(f"tab-{tabs[2]}").at(.3))
    handoff("Interrupted", 2, interrupt)
    t.shot("interrupted")

    t.say("Change world")
    text, title = ink(t, t.capture(draw=True), boxes(t, panes[2]))
    for world, change in (("Flat", lambda: t.set_world("flat-3d")), ("Bistro", lambda: t.menu("Bistro"))):
        change()
        film, begun = [], time.monotonic()
        while time.monotonic() - begun < 3 or t.state()["moving"]:
            film.append(ink(t, t.capture(draw=True), boxes(t, panes[2])))
        bistro(t) if world == "Bistro" else t.settle(20)
        t.check(min(a for a, _ in film) >= text * .7, f"To {world}: the text stays ({len(film)} pictures)")
        t.check(min(b for _, b in film) >= title * .7, f"To {world}: the title stays")

    t.say("Zoom out, pan, and go back to the main view")
    t.select_tab(10)
    t.move((400, 270))
    t.pinch(.75)
    t.settle(20)
    t.pan(60, 30)
    moved = t.settle(20)
    t.check(math.dist(full["camera"]["eye"], moved["camera"]["eye"]) > .01, "The camera moves away")
    whole("Zoomed out")
    t.shot("zoomed-out")
    t.action("FitToMainView")
    t.settle(20)
    whole("Main view")
    attached("Main view")
    t.shot("main-view")
