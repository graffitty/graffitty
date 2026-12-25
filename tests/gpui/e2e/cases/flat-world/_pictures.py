"""Measure text and coloured marks in pictures of the window."""
import contextlib
import os
import signal

from PIL import Image, ImageChops, ImageStat

MAGENTA, GREEN = "255;0;255", "0;255;0"


@contextlib.contextmanager
def server_held(t):
    """The test's own server answers nothing meanwhile, so a tab cannot get
    its terminals. Always goes on afterwards."""
    pid = t.server.process.pid
    os.kill(pid, signal.SIGSTOP)
    try:
        yield
    finally:
        os.kill(pid, signal.SIGCONT)


def crop(t, picture, box):
    scale = picture.width / t.state()["size"][0]
    x, y, w, h = box
    return picture.crop([round(n * scale) for n in (x, y, x + w, y + h)]).convert("RGB")


def mean(picture):
    return ImageStat.Stat(picture).mean


def light(picture):
    """The mean light of each channel. Unlike the pixel values, it stays the
    same when text moves by part of a pixel."""
    linear = [v / 255 / 12.92 if v <= 10 else ((v / 255 + .055) / 1.055) ** 2.4 for v in range(256)]
    return [sum(n * v for n, v in zip(channel.histogram(), linear)) / (picture.width * picture.height) for channel in picture.split()]


def off(a, b):
    """The mean difference of two pictures, from 0 to 1."""
    return sum(mean(ImageChops.difference(a, b))) / 3 / 255


def shift(a, b, reach=3):
    """By how many pixels `b` lines up best with `a`, and how unlike they are there."""
    a, b = a.convert("L"), b.convert("L")
    w, h = a.size
    inner = (reach, reach, w - reach, h - reach)
    base = a.crop(inner)
    tries = {(x, y): mean(ImageChops.difference(base, b.crop((inner[0] + x, inner[1] + y, inner[2] + x, inner[3] + y))))[0] / 255
             for x in range(-reach, reach + 1) for y in range(-reach, reach + 1)}
    best = min(tries, key=lambda k: (tries[k], abs(k[0]) + abs(k[1])))
    return best, tries[best]


def edges(picture):
    """How sharp text is: the mean step between neighbouring pixels."""
    grey = picture.convert("L")
    w, h = grey.size
    return sum(mean(ImageChops.difference(grey.crop((0, 0, w - 1, h - 1)), grey.crop((x, y, w - 1 + x, h - 1 + y))))[0]
               for x, y in ((1, 0), (0, 1))) / 255


def steep(picture):
    """How abrupt the edges of text are, whatever its amount: the step
    between neighbouring pixels that one in 200 exceeds. Blur lowers it."""
    grey = picture.convert("L")
    w, h = grey.size
    counts = ImageChops.difference(grey.crop((0, 0, w - 1, h)), grey.crop((1, 0, w, h))).histogram()
    left = (w - 1) * h / 200
    for step in range(255, 0, -1):
        left -= counts[step]
        if left <= 0:
            return step / 255
    return 0


def marks(a, b, above=64, still=38):
    """The share of `a`'s bright marks, such as a title, that `b` still has."""
    a, b = a.convert("L"), b.convert("L")
    ground = ImageStat.Stat(a).median[0]
    lit = a.point(lambda v: 255 * (v > ground + above))
    kept = ImageChops.multiply(lit, b.point(lambda v: 255 * (v > ground + still)))
    count = mean(lit)[0]
    return mean(kept)[0] / count if count else 0


class Spot:
    """The place and size of everything painted in one colour, however faint
    or blurred: its centre and its spread, in points."""
    def __init__(self, t, picture, color, area=None):
        scale = picture.width / t.state()["size"][0]
        left, top, width, height = area or t.state()["area"]
        part = crop(t, picture, (left, top, width, height))
        r, g, b = part.split()
        glow = ImageChops.subtract(ImageChops.darker(r, b), g) if color == MAGENTA else ImageChops.subtract(g, ImageChops.lighter(r, b))
        glow = glow.point(lambda v: v if v > 12 else 0)
        self.box = glow.getbbox()
        self.weight = mean(glow)[0] * glow.width * glow.height / 255 / scale ** 2
        if not self.box:
            return
        self.bright = glow.getextrema()[1]
        # The steepest step between neighbours, of its light: 1 at a hard edge, less when blurred.
        step = ImageChops.difference(glow.crop((0, 0, glow.width - 1, glow.height)), glow.crop((1, 0, glow.width, glow.height)))
        self.sharp = step.getextrema()[1] / max(1, self.bright)
        rows = glow.convert("F").resize((1, glow.height), Image.BOX).get_flattened_data()
        columns = glow.convert("F").resize((glow.width, 1), Image.BOX).get_flattened_data()
        (self.x, self.width), (self.y, self.height) = (self._spread(line, scale) for line in (columns, rows))
        self.x, self.y = self.x + left, self.y + top

    @staticmethod
    def _spread(line, scale):
        total = sum(line)
        middle = sum(i * v for i, v in enumerate(line)) / total
        return (middle + .5) / scale, (sum((i - middle) ** 2 * v for i, v in enumerate(line)) / total * 12) ** .5 / scale


def block(row, column, rows, columns, color):
    """A shell command that paints a solid block and leaves the cursor home."""
    return (f"clear; i=0; while [ $i -lt {rows} ]; do printf '\\033[%d;{column + 1}H\\033[48;2;{color}m%{columns}s\\033[0m' $(({row + 1}+i)) ''; "
            "i=$((i+1)); done; printf '\\033[1;1H'")


def from_here(t):
    """Let `t.gft`, and so `t.place`, act from the open tab's terminal."""
    t.pane_env = None
    (t.home / "pane-env").unlink(missing_ok=True)
