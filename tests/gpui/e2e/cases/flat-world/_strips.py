"""Find the status strips: the dark labels beside zoomed-out panes."""
import time

from PIL import Image

from _camera import seen

GROUND, PANEL = 34, 23  # The world's and a strip's brightness.
CELL = 4  # Points


def strips(t, picture, state, panes=None, area=None):
    """Every strip in a picture: its box in points and its strength, by pane.
    A strip belongs to the pane whose edge is nearest."""
    panes = panes or {p: owner(state, p) for p in t.tab_panes(state["tab"])}
    left, top, width, height = area or state["area"]
    scale = picture.width / t.state()["size"][0]
    # Clear of the tab bar, the docks and the status bar.
    left, top, width, height = left + 6, top + 6, width - 12, height - 12
    dark = picture.convert("L").crop([round(n * scale) for n in (left, top, left + width, top + height)])
    dark_mask = dark.point(lambda v: 255 * (v <= GROUND - 2))
    small = dark_mask.resize((int(width / CELL), int(height / CELL)), Image.BOX).point(lambda v: 255 * (v > 200))
    cells, found = small.load(), {}
    waiting = {(x, y) for x in range(small.width) for y in range(small.height) if cells[x, y]}
    while waiting:
        group, edge = [], [waiting.pop()]
        while edge:
            x, y = edge.pop()
            group.append((x, y))
            # Far enough to cross Main View's frame, which shows through a strip.
            for near in ((x + i, y + j) for i in range(-4, 5) for j in range(-4, 5)):
                if near in waiting:
                    waiting.remove(near)
                    edge.append(near)
        if len(group) < 40:
            continue
        xs, ys = zip(*group)
        x, y = max(0, min(xs) * CELL - CELL), max(0, min(ys) * CELL - CELL)
        part = [round(n * scale) for n in (x, y, (max(xs) + 2) * CELL, (max(ys) + 2) * CELL)]
        exact = dark_mask.crop(part).getbbox()
        box = [left + x + exact[0] / scale, top + y + exact[1] / scale, (exact[2] - exact[0]) / scale, (exact[3] - exact[1]) / scale]
        # The commonest brightness is the panel's, whatever its text.
        histogram = dark.crop(part).histogram()[:GROUND - 1]
        strength = (GROUND - histogram.index(max(histogram))) / (GROUND - PANEL)
        pane = min(panes, key=lambda p: gap(box, panes[p]))
        if pane not in found or found[pane][0][2] * found[pane][0][3] < box[2] * box[3]:
            found[pane] = box, strength
    return found


def owner(state, pane):
    """A pane's frame on screen."""
    x, y, w, h = state["rects"][f"t{pane}"]
    (left, top), (right, bottom) = seen(state, x, y), seen(state, x + w, y + h)
    return [left, top, right - left, bottom - top]


def gap(a, b):
    """The distance between two boxes; negative where they overlap."""
    across = max(a[0], b[0]) - min(a[0] + a[2], b[0] + b[2])
    down = max(a[1], b[1]) - min(a[1] + a[3], b[1] + b[3])
    return max(across, down) if min(across, down) < 0 else (max(across, 0) ** 2 + max(down, 0) ** 2) ** .5


def apart(a, b):
    """How far two sets of strips differ, in points; they must name the same panes."""
    if a.keys() != b.keys():
        return float("inf")
    return max((abs(m - n) for p in a for m, n in zip(a[p][0], b[p][0])), default=0)


def side(box, frame):
    """Which side of its pane a strip is on."""
    gaps = {"above": frame[1] - box[1] - box[3], "below": box[1] - frame[1] - frame[3],
            "left": frame[0] - box[0] - box[2], "right": box[0] - frame[0] - frame[2]}
    return max(gaps, key=gaps.get)


def look(t):
    picture = t.capture(draw=True)
    return strips(t, picture, t.state())


def painted(state):
    """`strips` as the app painted them: cheap enough to follow a motion."""
    top = state["area"][1]
    return {int(s["pane"][1:]): ([s["box"][0], s["box"][1] + top, *s["box"][2:]], s["alpha"]) for s in state["strips"]}


def motion(t, act):
    """The app's state from `act` until the view has come to rest: (time, on its way, state)."""
    frames, begun = [(0, True, t.state())], time.monotonic()
    act()
    while True:
        at, state = time.monotonic() - begun, t.state()
        if state["frames"] != frames[-1][2]["frames"] or not state["moving"]:
            frames.append((at, bool(state["moving"]), state))
        if not state["moving"] and at > .35:
            return frames
        if at > 10:
            t.need(False, "The view comes to rest")
        time.sleep(.008)  # A display frame.
