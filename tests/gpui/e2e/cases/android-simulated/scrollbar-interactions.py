import time

from _touch import TOUCH, calm, released, same_view

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    look = lambda: t.state()["panes"][str(pane)]
    t.check(t.state()["world"] == "flat-2d", "The world is Flat 2D")
    t.run("seq 1 2000", pane, "2000")
    calm(t)
    t.check(look()["history"] >= look()["rows"] * 5, "The output fills several pages of history")
    view = t.state()
    x, y, w, h = t.find("terminal-scroll-bar").bounds
    # The thumb is half its size at each end of the track, so aim clear of it.
    centre, above, below = ((x + w / 2, y + h * part) for part in (.5, .12, .88))

    def middle():
        """Setup: half-way through the history, which puts the thumb in the middle."""
        want = look()["history"] / 2
        t.move(t.find(f"terminal-surface-{pane}"))
        t.scroll((want - look()["scroll"]) * 15, steps=20)
        t.wait(lambda: abs(look()["scroll"] - want) < 3, "The view is half-way up", quiet=True)
        t.settle()
        return look()["scroll"]

    t.say("Drag the thumb up and down")
    for direction, part in (("older", -.2), ("newer", .2)):
        before = middle()
        t.move(centre)
        t.press()
        t.move((centre[0], centre[1] + h * part), seconds=.4)
        now = look()["scroll"]
        t.check((now - before) * -part > 2, f"Dragging the thumb shows {direction} rows ({before:.0f} to {now:.0f})")
        t.release()
    t.say("Click the empty track")
    for name, target, sign in (("above", above, 1), ("below", below, -1)):
        before = middle()
        t.click(target)
        t.soon(lambda: (look()["scroll"] - before) * sign > 0, f"Clicking {name} the thumb scrolls that way")
    t.say("Hold the empty track, then release away from it")
    for name, target, sign in (("above", above, 1), ("below", below, -1)):
        before = middle()
        t.move(target)
        t.press()
        t.soon(lambda: (look()["scroll"] - before) * sign > 0, f"Pressing {name} the thumb scrolls at once")
        first = look()["scroll"]
        t.soon(lambda: (look()["scroll"] - first) * sign > look()["rows"], f"Holding {name} the thumb keeps scrolling")
        t.move((target[0] - 80, target[1]))
        t.release()
        settled = look()["scroll"]
        time.sleep(.35)  # Longer than the track's repeat interval.
        t.check(look()["scroll"] == settled, "Releasing outside the track stops it")
    t.check(same_view(t.settle(), view), "The scrollbar never pans or zooms the view")
    t.check(not t.has("touch-selection-copy"), "The terminal starts no selection")
    before = t.ask("clipboard", text="NOTHING")["text"]
    t.action("Copy")
    t.check(t.ask("clipboard")["text"] == before, "No text was selected behind the scrollbar")
    released(t, pane)
