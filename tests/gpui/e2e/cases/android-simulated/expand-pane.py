"""Tap Expand and Restore on the pane without the keyboard. Simulated fingers on
the Mac app, not a phone."""
from _touch import TOUCH, beside, calm, split

SETUP = {"client": '[effects]\nprofile = "off"\n', **TOUCH}


def play(t):
    first = t.state()["pane"]
    pid = t.pid(first)
    second = split(t, first, beside(t))
    calm(t)
    tiles = {p: t.rect(p) for p in (first, second)}
    near = lambda p: max(abs(a - b) for a, b in zip(t.rect(p), tiles[p])) < 1
    for turn in (1, 2):
        t.check(t.state()["pane"] == second, "The other pane has the keyboard")
        t.tap(f"pane-header-{first}-expand")
        t.wait(lambda: t.rect(first)[2] > tiles[first][2] * 1.5 or t.rect(first)[3] > tiles[first][3] * 1.5, f"Turn {turn}: the tapped pane fills Main View")
        t.settle()
        t.check(t.state()["pane"] == first, "It has the keyboard")
        t.shot(f"expanded-{turn}")
        t.tap(f"pane-header-{first}-expand")
        t.wait(lambda: near(first) and near(second), f"Turn {turn}: the same button restores both")
        t.settle()
        t.tap(f"terminal-surface-{second}")
        t.wait(lambda: t.state()["pane"] == second, "A tap goes back to the other pane", quiet=True)
        t.settle()
    t.check(t.pid(first) == pid, "The shell is the same")
