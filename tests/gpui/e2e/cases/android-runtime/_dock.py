"""Steps shared by the cases about the docked lists."""
import time

from _touch import Finger, together


def panel(t, name):
    """The number of a panel, such as `agents`: its title is `dock-title-<number>`."""
    if name == "pane-status":
        # An added panel's title has a number of its own, which can change: the title above its list.
        shown = t.elements()
        if body := next((e.bounds for e in shown if e.name == drawn(t, name)), None):
            for e in shown:
                if e.name.startswith(("dock-title-", "inline-title-")) and 0 < body[1] - e.bounds[1] < 40 and abs(e.bounds[0] - body[0]) < 20:
                    t.pane_status = int(e.name.rsplit("-", 1)[1])
        return t.__dict__.get("pane_status")
    return int(drawn(t, name).rsplit("-", 1)[1])


def drawn(t, name):
    """The element a panel's content is in."""
    return next(key for key, p in t.state()["hits"]["panels"].items() if p["name"] == name)


def row(t, name, key):
    """Where a row of a list is drawn: left, top, width, height. None when scrolled away."""
    body = drawn(t, name)
    area, content = t.find(body).bounds, t.state()["hits"]["panels"][body]
    for hit, (x, y, w, h) in content["hits"]:
        if hit.endswith(key) and w and h:
            zoom = content["zoom"]
            return [area[0] + x * zoom, area[1] + y * zoom, w * zoom, h * zoom]
    return None


def widen(t, by, side=0, at=.4):
    """Drag a sidebar's inner edge, held `at` this part of its height; returns how far it moved."""
    edge = f"dock-sidebar-edge-{side}"
    before = t.find(edge).bounds[0]
    x, y = t.find(edge).at(.5, at)
    Finger(t, (x, y)).to((min(max(x + by, 4), t.state()["size"][0] - 4), y)).lift()
    t.settle()
    return t.find(edge).bounds[0] - before


def sessions(t, count):
    """Setup: more sessions than the list has room for."""
    for number in range(count):
        t.gft("session", "new", "-d", "-s", f"list-{number}")
    t.wait(lambda: len(t.state()["sessions"]) == count + 1, "The list has the new sessions", quiet=True)
    time.sleep(.3)
    t.settle()


def pinch(t, centre, before, after):
    """Two fingers, one above the other, go from `before` to `after` points apart."""
    x, y = centre
    fingers = [Finger(t, (x, y - before / 2), 1), Finger(t, (x, y + before / 2), 2)]
    time.sleep(.15)
    for _ in range(12):
        together(t, (fingers[0], 0, (before - after) / 24), (fingers[1], 0, (after - before) / 24))
        time.sleep(.03)
    for finger in fingers:
        finger.lift()
    t.settle()


def place(t, name):
    """Where a panel is: ("docked" or "floating", left, top, width, height), or None."""
    number, shown = panel(t, name), {e.name: e.bounds for e in t.elements()}
    if f"inline-panel-{number}" in shown:
        return "floating", *shown[f"inline-panel-{number}"]
    title, body = (shown.get(key) for key in (f"dock-title-{number}", drawn(t, name)))
    if not title and not body:
        return None
    x, y, w, h = title or body
    return "docked", x, y, w, (body[1] + body[3] - y if body else h)


def title(t, name, at=.5):
    """A point on a panel's title, docked or floating."""
    number = panel(t, name)
    return t.find(f"inline-title-{number}" if t.has(f"inline-title-{number}") else f"dock-title-{number}").at(at)


def carry(t, name, target, at=.5, seconds=.6):
    """Drag a panel by its title and let go."""
    finger = Finger(t, title(t, name, at)).to(target, seconds)
    time.sleep(.15)
    finger.lift()
    t.settle(30)


def side_of(t, name):
    """The edge a docked panel is on, or None."""
    now = place(t, name)
    if not now or now[0] != "docked":
        return None
    width, height = t.state()["size"]
    _, x, y, w, h = now
    if w < width * .6 and h > 100:
        return "left" if x < 20 else "right"
    return "top" if y < height / 2 else "bottom"
