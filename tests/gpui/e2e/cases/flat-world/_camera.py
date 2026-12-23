"""Follow the one camera of a flat world while it moves."""
import math
import time

from PIL import ImageChops

GLIDE = .42  # Push/Pull's one clock, tab_transition.rs DURATION.
# As per-tab-camera-view.md: typing has no camera of its own.
STILL = '''[effects.camera]
zoom = 1.0
tilt_limit_deg = 0.0
drift_px = 0.0
zoom_mode = "typing"
dof_blur_amount = 0.0
[effects.sheet]
typing_shape = "flat"
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''


def seen(state, x, y):
    """Where a layout point is on screen, on the 3D sheet too."""
    view, area = state["view"], state["area"]
    x, y = view["x"] + (x - area[0]) * view["scale"], area[1] + view["y"] + (y - area[1]) * view["scale"]
    if not state["wall"]:
        return x, y
    (left, top, width, height), grid = state["wall"]["area"], state["wall"]["grid"]
    u, v = (x - left) / width * 8, (y - top) / height * 8
    i, j = (max(0, min(7, math.floor(n))) for n in (u, v))
    u, v = u - i, v - j
    a, b, c, d = grid[j][i], grid[j][i + 1], grid[j + 1][i], grid[j + 1][i + 1]
    if not all((a, b, c, d)):
        return math.inf, math.inf
    return tuple(a[k] * (1 - u) * (1 - v) + b[k] * u * (1 - v) + c[k] * (1 - u) * v + d[k] * u * v for k in (0, 1))


def corners(state):
    left, top, width, height = state["area"]
    return [seen(state, left + width * u, top + height * v) for u, v in ((0, 0), (1, 1), (.25, .7))]


def apart(a, b):
    """How far apart two views are, in points on screen."""
    return max(math.dist(p, q) for p, q in zip(corners(a), corners(b)))


class Flight:
    """Runs `act` and records what is painted until the view rests."""
    def __init__(self, t, act, seconds=10.):
        self.t, self.start = t, t.state()
        self.frames, begun = [], time.monotonic()
        act()
        changed = time.monotonic()
        while True:
            state, now = t.state(), time.monotonic()
            if not self.frames or state["frames"] != self.frames[-1][1]["frames"]:
                if not self.frames or state["view"] != self.frames[-1][1]["view"] or state["wall"] != self.frames[-1][1]["wall"]:
                    changed = now
                self.frames.append((now, state))
            if not state["moving"] and now - changed > .4:
                break
            if now - begun > seconds:
                t.need(False, f"The view comes to rest within {seconds:g} s")
            time.sleep(.004)
        self.end = self.frames[-1][1]
        self.gap = max([b[0] - a[0] for a, b in zip(self.frames, self.frames[1:]) if a[1]["moving"]], default=0)

    @property
    def animated(self):
        return any("tab" in state["moving"] for _, state in self.frames)

    def smooth(self, label, duration=GLIDE):
        """The camera goes straight to its place in one motion, without a cut."""
        path = [(at, apart(state, self.end)) for at, state in self.frames]
        whole = max(away for _, away in path)
        cut, back = "", ""
        # A smoothstep's top speed is 1.875 times its average. The painted
        # frame may be up to the longest gap older than the time it was read.
        for (a, before), (b, after) in zip(path, path[1:]):
            most = whole * 1.875 * (b - a + self.gap + .034) / duration + 2
            if abs(after - before) > most:
                cut = cut or f" - it moves {abs(after - before):.0f} points in {b - a:.3f} s"
            if after > before + 2 and before < whole * .5:
                back = back or f" - it goes back from {before:.0f} to {after:.0f} points away"
        self.t.check(not cut, f"{label}: no jump{cut}")
        self.t.check(not back, f"{label}: it lands in one motion{back}")


class Film:
    """Pictures of a tab switch: the last one before the click, then one drawn
    at each of `moments`, in seconds of the switch, which runs in slow motion."""
    def __init__(self, t, tab, moments):
        t.move(t.find(f"tab-{tab}").at(.3))
        t.settle(20)
        self.pictures, self.states, going = [], [], []
        x, y = t.at
        click = dict(x=x, y=y, button="left", clicks=1)
        self.before, self.start = t.capture(draw=True).convert("RGB"), t.state()
        with t.slow_motion() as slow:
            t.send(dict(type="down", **click), dict(type="up", **click))
            begun, self.late = time.monotonic(), 0
            for moment in moments:
                time.sleep(max(0, begun + moment * slow - time.monotonic()))
                going.append("tab" in t.state()["moving"])
                picture = t.capture(draw=True)
                self.late = max(self.late, (time.monotonic() - begun) / slow - moment)
                self.pictures.append(picture.convert("RGB"))
                self.states.append(t.state())
        self.flying = ["tab" in state["moving"] for state in self.states]
        self.end = t.settle(20)
        self.landed = t.capture(draw=True).convert("RGB")
        # The switch may land between the request and the picture. A picture
        # that still differs from the landed one was in flight.
        self.last = self.flying[-1] or going[-1] and ImageChops.difference(self.pictures[-1], self.landed).getbbox() is not None


def film(t, tab, moments, least):
    """A `Film` without a stall of the Mac, with `least` pictures in flight."""
    origin = t.state()["tab"]
    for _ in range(25):
        made = Film(t, tab, moments)
        if sum(made.flying) >= least:
            return made
        t.select_tab(t.order().index(origin))
    t.need(False, "The Mac repaints often enough to judge the switch")


def landing(t, tab, moments, arrived):
    """A `film` whose last picture is taken just before the switch lands. The
    clock starts a moment after the click, so try later and later until
    `arrived` says that the picture is in place, or the switch is over."""
    origin, best = t.state()["tab"], None
    for n in range(14):
        made = film(t, tab, (*moments, .37 + n * .006), len(moments))
        if made.last:
            best = made
            if arrived(made):
                break
        t.select_tab(t.order().index(origin))
    t.need(best, "A picture is taken just before the switch lands")
    return best


def watch(t, act, again):
    """A flight without a stall of the Mac; `again` goes back for a new try."""
    for _ in range(5):
        flight = Flight(t, act)
        if flight.gap < .1:
            return flight
        again()
        t.settle()
    t.need(False, "The Mac repaints often enough to judge the motion")
