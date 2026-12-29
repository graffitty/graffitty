"""The typing camera keeps the cursor in the room the docks leave.

Every arrangement is made with fingers: Agents on the left, Sessions on the right,
Pane Status along the top or bottom. A program puts a green cursor near the
terminal's first or last cell.
Not covered: the same with the keyboard open or the phone sideways, and a foldable."""
import time

from _dock import drawn, panel, place, widen
from _touch import Finger, apart, calm, main_view, no_physics, python, released, same_view, together, under, view_text

LOOK = """[effects.camera]
zoom = {}
zoom_mode = "typing"
tilt_limit_deg = 0.0
drift_px = 0.0
[effects.behavior]
enter_duration = 0.4
idle_after = 4.0
leave_duration = 0.4
[effects.terminal.typing_pane_zoom]
scale = 1.0
"""
SETUP = {"client": LOOK.format(1.15)}
TIMEOUT = 480
CURSOR = r"""
import os, signal, termios, tty
old = termios.tcgetattr(0)
tty.setraw(0)
edge = None
def draw(*_):
    if edge is None: return
    columns, rows = os.get_terminal_size()
    row, column = (min(3, rows), min(2, columns)) if edge == b'l' else (max(1, rows - 2), max(1, columns - 2))
    os.write(1, b'\x1b[2J\x1b[2 q\x1b]12;#00ff00\x07\x1b[%d;%dH' % (row, column))
signal.signal(signal.SIGWINCH, draw)
try:
    os.write(1, b'\x1b[2J\x1b[HDOCK_READY')
    while (key := os.read(0, 1)) != b'q':
        edge = key
        draw()
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, old)
"""
# Each zoom: (left, right, band), the sidebars as a part of the window's width.
ARRANGEMENTS = {
    1.15: [(.32, 0, None), (.22, .22, None), (0, 0, "top"), (.22, .22, "bottom"), (0, 0, None)],
    2.: [(0, .32, None), (.3, .3, None), (0, 0, "bottom"), (.22, .22, "top")],
}


def shown(t, name, on):
    """Open or close a panel with its command."""
    if bool(place(t, name)) != on:
        t.action({"agents": "Agents", "sessions": "AllSessions", "pane-status": "PaneStatus"}[name])
        t.wait(lambda: bool(place(t, name)) == on, f"{name} {'opens' if on else 'closes'}", quiet=True)
        t.settle(30)


def move(t, name, target):
    """Drag a docked panel elsewhere, by a part of its title that nothing covers."""
    _, x, _, wide, _ = place(t, name)
    before = 0
    way, side = (1, 0) if x < 20 else (-1, 1)
    if wide < 150 and t.has(f"dock-sidebar-edge-{side}"):  # A rail has no title, and the ⋯ button covers a narrow one.
        before = widen(t, (150 - wide) * way, side)
    # The strip that resizes a bottom dock reaches over most of its title: the lowest points are free.
    at = t.find(f"dock-title-{panel(t, name)}").at(.5, .9)
    Finger(t, at).to(target, .8).lift()
    t.settle(30)
    if before and t.has(f"dock-sidebar-edge-{side}"):
        widen(t, -before, side)


def arrange(t, left, right, band):
    width, height = t.state()["size"]
    top = t.bar()
    middle = height * .5
    for name in ("agents", "sessions", "pane-status"):
        shown(t, name, False)
    sides = [side for side in (("agents", left, 12, 0), ("sessions", right, width - 12, 1)) if side[1]]
    for name, _, x, side in sides:
        shown(t, name, True)
        if (place(t, name)[1] < width / 3) != (side == 0):
            move(t, name, (x, middle))
    for name, share, _, side in sides:
        way = 1 if side == 0 else -1
        widen(t, way * (width * share - place(t, name)[3]), side)
    if band:
        shown(t, "pane-status", True)
        area = t.state()["area"]
        if not t.has(f"dock-row-edge-{32 if band == 'top' else 48}"):
            move(t, "pane-status", (area[0] + area[2] / 2, top + 12 if band == "top" else height - 12))
        grow(t, band, 120 - row(t, band))
    t.settle(30)


def row(t, band):
    """How tall the band is, its gap included."""
    return t.find("dock-row-edge-32").at()[1] - t.bar() if band == "top" else t.state()["size"][1] - t.find("dock-row-edge-48").at()[1]


def grow(t, band, by, seconds=.5, each=None):
    finger = Finger(t, t.find("dock-row-edge-32" if band == "top" else "dock-row-edge-48").at(.5))
    by *= 1 if band == "top" else -1
    for _ in range(10):
        finger.by(0, by / 10, seconds / 10)
        if each:
            each()
    finger.lift()
    t.settle(30) if not each else None


def drawn_at(state, top, x, y):
    """Where a layout point is in the window; `top` is where the tab bar ends."""
    view, area = state["view"], state["area"]
    return view["x"] + (x - area[0]) * view["scale"], top + view["y"] + (y - area[1]) * view["scale"]


def cell(t, pane, edge, top, corner=None):
    """The cursor's cell on screen: left, top, right, bottom.
    With the terminal's corner in the layout it is all from one frame, also while the camera moves."""
    state = t.state()
    x, y = drawn_at(state, top, *corner) if corner else t.find(f"terminal-surface-{pane}").bounds[:2]
    columns, rows = state["panes"][str(pane)]["columns"], state["panes"][str(pane)]["rows"]
    column, line = (min(2, columns) - 1, min(3, rows) - 1) if edge == "l" else (max(1, columns - 2) - 1, max(1, rows - 2) - 1)
    metrics, scale = state["metadata"][str(pane)]["font_metrics"], state["view"]["scale"]
    wide, tall = metrics["width"] * scale, metrics["height"] * scale
    return x + column * wide, y + line * tall, x + (column + 1) * wide, y + (line + 1) * tall


def inside(t, box, slack=1.5):
    x, y, w, h = t.state()["area"]
    return box[0] >= x - slack and box[1] >= y - slack and box[2] <= x + w + slack and box[3] <= y + h + slack


def green(t, box):
    """How many pixels of the cell have the cursor's colour."""
    picture = t.capture().convert("RGB")
    scale = picture.width / t.state()["size"][0]
    part = picture.crop([round(v * scale) for v in box])
    return sum(g > 180 and r < 90 and b < 90 for r, g, b in part.get_flattened_data())


def play(t):
    pane = t.state()["pane"]
    no_physics(t)
    hide_status_line(t)
    widen(t, 100)
    python(t, CURSOR, "DOCK_READY")
    for zoom, arrangements in ARRANGEMENTS.items():
        if zoom != 1.15:
            t.relaunch(LOOK.format(zoom))
            t.wait(lambda: t.window_kind() or t.has("server-rows"), "The app starts again", quiet=True)
            t.enter()
            no_physics(t)
            hide_status_line(t)
        for left, right, band in arrangements:
            check(t, pane, zoom, left, right, band)
    t.keys("q")
    for name in ("agents", "sessions", "pane-status"):
        shown(t, name, False)
    released(t, pane)


def hide_status_line(t):
    """It comes back with every start of the app."""
    line = drawn(t, "status-line")
    if t.has(line):
        t.menu("Status Line")
        t.wait(lambda: not t.has(line), "The status line is hidden", quiet=True)
        t.settle(30)


def check(t, pane, zoom, left, right, band):
    name = " and ".join(filter(None, (left and f"left {left:.0%}", right and f"right {right:.0%}", band))) or "no docks"
    t.say(f"{name}, typing zoom {zoom}")
    calm(t)
    arrange(t, left, right, band)
    main_view(t)
    top, (width, height) = t.bar(), t.state()["size"]
    x, y, w, h = t.state()["area"]
    held = x > 20, x + w < width - 20, y > 100, y + h < height - 20
    t.check(held == (bool(left), bool(right), band == "top", band == "bottom"), f"Only these docks take room ({x:.0f}, {y:.0f}, {w:.0f}, {h:.0f})")
    if band:
        _, px, py, pw, ph = place(t, "pane-status")
        t.check(not (x < px + pw / 2 < x + w and y < py + ph / 2 < y + h), "The band is outside the main area")
    for edge in ("l", "r"):
        t.keys(edge)  # The cursor is there before the zoom: the camera cannot know where a program will move it.
        time.sleep(.6)
        saved = calm(t)
        corner = under(t, t.find(f"terminal-surface-{pane}").bounds[:2])
        t.keys(edge)
        lost, samples, end = [], 0, time.monotonic() + 1.5
        while time.monotonic() < end:
            box = cell(t, pane, edge, top, corner)
            samples += 1
            if not inside(t, box):
                lost.append([round(v) for v in box])
        where = "first" if edge == "l" else "last"
        t.check(not lost, f"The {where} cursor stays in the main area while zooming ({samples} samples{f', outside at {lost[0]}' if lost else ''})")
        scale = t.state()["view"]["scale"] / saved["view"]["scale"]
        t.check(abs(scale - zoom) < .06, f"The camera reaches its zoom ({scale:.2f})")
        box = cell(t, pane, edge, top)
        t.check(inside(t, box) and green(t, box) > 20, f"The whole cell is in the main area, and the green cursor is painted there ({green(t, box)} pixels)")
        if edge == "r":
            t.shot(f"{name.replace(' ', '-').replace('%', '')}")
        t.check(same_view(saved, calm(t)), "Afterwards the view is as it was")
    if band:
        for by in (40, -40):
            t.keys("r")
            time.sleep(.6)
            lost = []
            grow(t, band, by, .8, lambda: lost.append(cell(t, pane, "r", top)) if not inside(t, cell(t, pane, "r", top), 3) else None)
            t.settle(30)
            t.check(not lost, f"The cursor stays in view while the band {'grows' if by > 0 else 'shrinks'}{f' (outside at {lost[0]})' if lost else ''}")
    calm(t)
    main_view(t)
    x, y, w, h = t.state()["area"]
    at = x + w / 2, y + h / 2
    fingers = [Finger(t, (at[0], at[1] - 80), 1), Finger(t, (at[0], at[1] + 80), 2)]
    time.sleep(.15)
    together(t, (fingers[0], 0, -10), (fingers[1], 0, 10))  # Past the pinch's slack.
    time.sleep(.2)
    anchor, before = under(t, at), t.state()["view"]["scale"]
    for _ in range(10):
        together(t, (fingers[0], .8, -1.4), (fingers[1], .8, 2.6))
        time.sleep(.03)
    t.soon(lambda: apart(drawn_at(t.state(), top, *anchor), (at[0] + 8, at[1] + 6)) < 3 and t.state()["view"]["scale"] > before * 1.1,
           "A pinch keeps the point between the fingers under them")
    for finger in fingers:
        finger.lift()
    t.settle(30)
