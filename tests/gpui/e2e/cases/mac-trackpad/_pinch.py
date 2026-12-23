"""Trackpad pinches that also pan, followed on a painted marker.

The input enters where the native AppKit monitor delivers it. That monitor
(`tab_strip_macos.m`) and real fingers are not covered here."""
from PIL import ImageChops


SETUP = {"client": '[effects]\nprofile = "off"\n'}


def world(t, path, name):
    """Setup: choose a world by its command."""
    t.keys("ctrl+a")
    t.type(f":{name}", enter=True)
    t.wait(lambda: t.state()["world"] == path, f"{path} opens")
    t.settle()


def magenta(t, picture=None):
    """The painted marker's bounds in points: left, top, right, bottom."""
    picture = picture or t.capture()
    scale = picture.width / t.state()["size"][0]
    r, g, b, _ = picture.split()
    lit = [band.point(lambda v, keep=keep: 255 * keep(v)) for band, keep in
           ((r, lambda v: v > 150), (g, lambda v: v < 90), (b, lambda v: v > 150))]
    box = ImageChops.multiply(ImageChops.multiply(lit[0], lit[1]), lit[2]).getbbox()
    return [n / scale for n in box] if box else None


def centre(box):
    return (box[0] + box[2]) / 2, (box[1] + box[3]) / 2


def mark(t, column=44, row=12):
    """Setup: print one magenta cell pair; returns its centre."""
    t.type(f"clear; printf '\\033[{row + 1};{column + 1}H\\033[48;2;255;0;255m  \\033[0m\\033[1;1H'", enter=True)
    t.wait(lambda: magenta(t), "The marker is painted")
    t.settle()
    return centre(magenta(t))


class Pinch:
    """Two fingers on the trackpad. The zoom point starts at the pointer and
    moves with the fingers; the marker under it must follow."""
    def __init__(self, t, target):
        self.t, self.mouse, self.error, self.samples = t, target, 0, 0
        t.move(target, seconds=.2)
        self.lift()

    def lift(self):
        """A new gesture starts at the pointer, over whatever is there."""
        self.point = self.mouse
        self.marker = centre(magenta(self.t))
        # The marker's place relative to the zoom point, at the zoom it was read.
        self.offset = [m - p for m, p in zip(self.marker, self.point)]
        self.scale = 1

    def step(self, factor, dx=0, dy=0):
        t = self.t
        before = t.state()["view"]
        x, y = self.point
        self.point = x + dx, y + dy
        self.scale *= factor
        # As the native monitor: the shared motion, then the magnification.
        events = []
        if dx or dy:
            events.append(dict(type="pinch", x=x, y=y, delta=0, dx=dx, dy=dy, ax=self.mouse[0], ay=self.mouse[1]))
        if factor != 1:
            events.append(dict(type="pinch", x=self.point[0], y=self.point[1], delta=factor - 1, ax=self.mouse[0], ay=self.mouse[1]))
        t.send(*events)
        t.wait(lambda: t.state()["view"] != before, "The view follows the fingers", 3, quiet=True)
        self.watch()

    def watch(self):
        box = magenta(self.t)
        if box:
            want = [p + o * self.scale for p, o in zip(self.point, self.offset)]
            self.error = max(self.error, *(abs(a - b) for a, b in zip(centre(box), want)))
            self.samples += 1

    def steady(self, label):
        self.t.check(self.samples and self.error < 2, f"{label}: the marker stays with the zoom point in all {self.samples} frames (off by {self.error:.2f} points at most)")


def zoom(t):
    return t.state()["view"]["scale"]
