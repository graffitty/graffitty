"""Follow the camera between places in Bistro. `t.open_bistro` needs the world
pack, which is not in this repository: without one the case fails there."""
import array
import math
import time


def enter(t):
    """Open Bistro, once the test connection tells where its camera is."""
    t.open_bistro()
    t.wait(lambda: t.state()["camera"], "The camera is there")


def sessions(t, count):
    """Sessions with a live terminal each: their panes and shells' process ids.
    In GPUI a session has a place in the world, which its tabs share (unit test
    `fourteen_bistro_tabs_in_one_session_keep_the_same_authored_surface_without_flight`)."""
    shells = []
    while True:
        t.settle(30)
        shells.append((t.state()["pane"], t.pid(t.state()["pane"])))
        if len(shells) == count:
            return shells
        t.action("NewSession")
        t.wait(lambda: t.state()["pane"] not in [None, *(pane for pane, _ in shells)] and t.state()["ready"], "Another session opens", 20, quiet=True)


def index(t):
    state = t.state()
    return next(i for i, s in enumerate(state["sessions"]) if s["id"] == state["workspace"])


def choose(t, target):
    """Ask for a session, as its shortcut does. Those after the eighth have
    none, as the ninth shortcut is for the last one: step to them from their
    neighbour, or back from the first."""
    if target < 8:
        return t.action(f"SelectSession{target + 1}")
    at, last = index(t), len(t.state()["sessions"]) - 1
    if target == last:
        return t.action("SelectSession9")
    t.need(target in (at + 1, at - 1), "The session can be reached in one step")
    t.action("NextSession" if target == at + 1 else "PreviousSession")


def go(t, target):
    if index(t) != target:
        choose(t, target)
        t.wait(lambda: index(t) == target and t.state()["ready"], f"Session {target + 1} opens", 20, quiet=True)
    return t.settle(30)


def flight(t, act, label):
    """Watch the camera on its way after `act`: no cut, and a landing in one motion."""
    with t.slow_motion() as slow:
        frames, times, begun = [t.state()], [0], time.monotonic()
        act()
        while time.monotonic() - begun < 40:
            state = t.state()
            if state["frames"] != frames[-1]["frames"]:
                frames.append(state)
                times.append((time.monotonic() - begun) / slow)
            if not state["moving"] and times[-1] > .4:
                break
    t.need(len(frames) > 20, f"{label}: enough frames to judge ({len(frames)})")
    # A frame's time is known to within the gap before it: judge the motion
    # over 60 ms, and longer where the Mac stalled.
    parts, first, gaps = [], 0, [0, *(b - a for a, b in zip(times, times[1:]))]
    for i in range(1, len(frames)):
        if times[i] - times[first] < max(.06, 5 * (gaps[first] + gaps[i])):
            continue
        a, b, span = frames[first]["camera"], frames[i]["camera"], times[i] - times[first]
        turn = math.acos(max(-1, min(1, sum(p * q for p, q in zip(a["forward"], b["forward"])))))
        parts.append((times[i], math.dist(a["eye"], b["eye"]) / span, math.degrees(turn) / span, abs(b["lens"] / a["lens"] - 1) / span))
        first = i
    path = sum(math.dist(a["camera"]["eye"], b["camera"]["eye"]) for a, b in zip(frames, frames[1:]))
    t.need(path > .1 and len(parts) > 10, f"{label}: the camera moves ({path:.1f} m)")
    # Nothing moves, turns or zooms far faster than just before and after.
    cut = [parts[i][0] for i in range(2, len(parts) - 1) for value, least in ((1, path * .2), (2, 6), (3, .1))
           if parts[i][value] > max(least, 2.5 * max(parts[j][value] for j in (i - 2, i - 1, i + 1)))]
    t.check(not cut, f"{label}: no cut" + (f" (at {cut[0]:.2f} s)" if cut else ""))
    # Slowing down on the way, round an obstacle, is fine: judge the approach.
    peak = max(p[1] for p in parts)
    late = [p[1] for p in parts if p[0] >= times[-1] * .75]
    top, slow, again = max(late), None, False
    for value in late[late.index(top):]:
        if slow is None and value >= top * .4:
            continue
        slow = min(value, slow or value)
        again = again or value > slow * 1.5 and value > max(top, peak * .3) * .1
    t.check(late[-1] < peak * .35 and not again, f"{label}: it lands in one motion ({' '.join(f'{v:.1f}' for v in late)} m/s)")
    t.settle(30)
    return frames


def same(a, b, near=.002):
    return math.dist(a["camera"]["eye"], b["camera"]["eye"]) < near and math.dist(a["camera"]["forward"], b["camera"]["forward"]) < near


def triangles(t, low, high):
    """The world's triangles that reach into a box, from its GFT1 mesh
    (crates/world-core/src/landscape.rs)."""
    found = []
    with next((t.home / "data/graffitty/worlds").rglob("bistro.mesh")).open("rb") as mesh:
        def word():
            return int.from_bytes(mesh.read(4), "little")

        mesh.seek(4)
        count, width, height = word(), word(), word()
        mesh.seek(8 + width * height * 8, 1)
        for _ in range(count):
            for _ in range(2):  # The textures.
                mesh.seek(word(), 1)
            mesh.seek(4, 1)
            vertices, indices = word(), word()
            points, corners = array.array("f", mesh.read(vertices * 28)), array.array("I", mesh.read(indices * 4))
            x, y, z = (points[i::7] for i in range(3))
            # Below, inside or above the box on each axis, as bits.
            sides = bytes((a < low[0]) | (a > high[0]) << 1 | (b < low[1]) << 2 | (b > high[1]) << 3 | (c < low[2]) << 4 | (c > high[2]) << 5
                          for a, b, c in zip(x, y, z))
            each = iter(corners)
            found += [tuple((x[i], y[i], z[i]) for i in three) for three in zip(each, each, each)
                      if not sides[three[0]] & sides[three[1]] & sides[three[2]]]
    return found


def hits(start, end, triangle):
    """Whether a line goes through a triangle."""
    def minus(p, q):
        return p[0] - q[0], p[1] - q[1], p[2] - q[2]

    def cross(p, q):
        return p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]

    def dot(p, q):
        return p[0] * q[0] + p[1] * q[1] + p[2] * q[2]

    way, one, two = minus(end, start), minus(triangle[1], triangle[0]), minus(triangle[2], triangle[0])
    across = cross(way, two)
    size = dot(one, across)
    if abs(size) < 1e-12:
        return False
    off = minus(start, triangle[0])
    u, turned = dot(off, across) / size, cross(off, one)
    v, at = dot(way, turned) / size, dot(two, turned) / size
    return u >= 0 and v >= 0 and u + v <= 1 and 0 <= at <= 1


def obstructed(t, eyes, room=.15):
    """Where the path, or a line `room` metres beside it, goes through the scenery."""
    low, high = ([edge(e[i] for e in eyes) + side for i in range(3)] for edge, side in ((min, -room), (max, room)))
    near = [(tri, [min(p[i] for p in tri) for i in range(3)], [max(p[i] for p in tri) for i in range(3)]) for tri in triangles(t, low, high)]
    t.need(near, "The scenery around the path is known")
    beside = [(0, 0, 0)] + [tuple(side * room * (i == axis) for i in range(3)) for axis in range(3) for side in (1, -1)]
    for a, b in zip(eyes, eyes[1:]):
        close = [tri for tri, least, most in near if all(least[i] <= max(a[i], b[i]) + room and most[i] >= min(a[i], b[i]) - room for i in range(3))]
        for by in beside:
            start, end = ([p + q for p, q in zip(point, by)] for point in (a, b))
            if any(hits(start, end, tri) for tri in close):
                return [round(v, 2) for v in a]
    return None
