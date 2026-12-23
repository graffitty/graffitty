"""Pinch and pan over a terminal in Bistro, then an ordinary wheel turn.
Ported from a Windows replay: Windows and its gesture events are not covered.
The pointer pan enters as the points it moves the view; the trackpad monitor
that sets its speed is not covered."""
import sys
from pathlib import Path

from _tty import Tty
from PIL import ImageChops, ImageFilter

sys.path.append(str(Path(__file__).parents[1] / "mac-trackpad"))
import _pinch  # noqa: E402
from _pinch import SETUP, Pinch, centre, zoom  # noqa: E402,F401


def magenta(t, picture=None):
    """The marker's bounds in points; the street's small magenta lamps do not count."""
    picture = (picture or t.capture()).convert("RGB")
    scale = picture.width / t.state()["size"][0]
    r, g, b = picture.split()
    lit = ImageChops.multiply(ImageChops.multiply(r.point(lambda v: 255 * (v > 240)), g.point(lambda v: 255 * (v < 15))), b.point(lambda v: 255 * (v > 240)))
    box = lit.filter(ImageFilter.MinFilter(15)).getbbox()
    return [(n + side) / scale for n, side in zip(box, (-7, -7, 7, 7))] if box else None


_pinch.magenta = magenta


def play(t):
    t.open_bistro()
    t.settle(30)
    tty = Tty(t)
    # The marker is a third across and nearly halfway down, off the centre.
    tty.write("".join(f"gesture history {i}\r\n" for i in range(80)) + "\x1b[13;45H\x1b[48;2;255;0;255m  \x1b[0m\x1b[10;20H", "gesture history 79")
    t.move(300, 250)
    t.pinch(.7)  # Away from Main View, which holds a zoom that passes it.
    t.settle(30)
    fingers = Pinch(t, centre(magenta(t)))
    start = zoom(t)

    t.say("Pinch in two steps while the pointer drifts")
    fingers.step(1.2)
    t.move(fingers.mouse[0] + 60, fingers.mouse[1] + 30)
    fingers.step(1.1)
    t.settle(30)
    fingers.watch()
    t.check(abs(zoom(t) / start - 1.32) < .001, f"Each step counts once: 1.2 x 1.1 ({zoom(t) / start:.4f})")
    fingers.steady("Zoom only")
    t.shot("zoom-only")

    t.say("Pan, then pinch on")
    before = centre(magenta(t))
    fingers.step(1, 36, -15)
    t.settle(30)
    after = centre(magenta(t))
    t.check(abs(after[0] - before[0] - 36) < 2 and abs(after[1] - before[1] + 15) < 2, f"The view pans by (36, -15) ({after[0] - before[0]:.1f}, {after[1] - before[1]:.1f})")
    fingers.step(1.1)
    t.settle(30)
    fingers.watch()
    fingers.steady("Zoom after the pan")
    t.shot("zoom-and-pan")

    t.say("Fingers up: a wheel turn scrolls the history again")
    scale, scroll = zoom(t), t.state()["panes"][str(tty.pane)]["scroll"]
    t.move(tty.cell(50.5, 15.5))
    t.scroll(1, lines=True)
    t.soon(lambda: t.state()["panes"][str(tty.pane)]["scroll"] > scroll, "The wheel scrolls the terminal")
    t.settle(30)
    t.check(zoom(t) == scale, "It does not zoom")
    t.shot("wheel")
    tty.got("", "The program received nothing")
    tty.finish()
