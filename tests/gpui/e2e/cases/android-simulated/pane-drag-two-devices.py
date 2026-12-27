"""A phone drags a pane of a tab that a computer also shows. Main View takes the size
of the device in use, which must not pull the pane from under the finger."""
import runpy
import time
from pathlib import Path

from _touch import apart, inside, phone, remote_server

SETUP = {"server_config": remote_server()}
drag = runpy.run_path(str(Path(__file__).parent / "pane-drag-touch.py"))
follows, hold = drag["follows"], drag["hold"]
QUIET = 3.3  # The server keeps the size for whoever used it in the last 3 seconds.


def play(t):
    left = t.state()["pane"]
    t.settle(30)
    with phone(t) as p:
        p.wait(lambda: str(left) in p.state()["panes"], "The phone shows the tab", quiet=True)
        p.ask("resize", width=411, height=840)
        right = t.split(left)
        p.settle(30)
        wide = t.state()["area"]
        p.check(apart(p.state()["area"][2:], wide[2:]) < 2, "The phone shows the computer's layout")

        p.say("The phone's first touch drags a title")
        time.sleep(QUIET)
        finger = hold(p, left)
        for move in ((10, 15), (30, 25), (40, 25)):
            finger.by(*move)
            follows(p, left, finger, "The pane stays under the finger")
        time.sleep(.5)
        p.check(apart(p.state()["area"][2:], wide[2:]) < 2, "The panes keep their places while it is held")
        finger.to(p.on_sheet(wide[0] + wide[2] * .95, wide[1] + wide[3] * .5), .4)
        follows(p, left, finger, "It stays there over the other pane")
        finger.lift()
        p.wait(lambda: p.state()["rects"][f"t{left}"][0] > p.state()["rects"][f"t{right}"][0], "It lands where the finger let go")
        p.wait(lambda: p.state()["area"][2] < 411, "Then Main View takes the phone's size")

        p.say("The computer takes the size back during a drag")
        p.settle(30)
        time.sleep(QUIET)
        finger = hold(p, right)
        finger.by(0, 80)
        follows(p, right, finger, "The pane stays under the finger")
        time.sleep(QUIET)
        t.click(f"pane-header-{left}")
        p.wait(lambda: apart(p.state()["area"][2:], wide[2:]) < 2, "The computer's layout arrives", 8)
        for move in ((20, 30), (-10, 30)):
            finger.by(*move)
            # The pane is as wide as the computer's tile now, so its title is what counts.
            p.soon(lambda: inside(p.find(f"pane-header-{right}").bounds, [*finger.at, 0, 0], 1), "Its title is still under the finger")
        x, _, width, _ = p.state()["rects"][f"t{left}"]
        p.check(x > wide[2] / 2 and width > wide[2] / 3, "The other pane has the computer's size too")
        finger.lift()
        p.settle(30)
