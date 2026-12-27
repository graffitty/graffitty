"""A pane dragged by its title stays under the finger, and lands where it is shown."""
import time

from _touch import TOUCH, Finger, main_view, new_tab, split, tap_tab

SETUP = TOUCH
GRAB = .4


def off(t, pane, finger):
    """How far the title is from the point the finger grabbed, in window points."""
    x, y, width, height = t.find(f"pane-header-{pane}").bounds
    return finger.at[0] - x - GRAB * width, finger.at[1] - y - .5 * height


def hold(t, pane):
    return Finger(t, t.find(f"pane-header-{pane}").at(GRAB))


# Android hands over a quick move's last sample a step behind: allow that much.
def follows(t, pane, finger, message, slack=8):
    t.soon(lambda: t.has(f"pane-header-{pane}") and max(map(abs, off(t, pane, finger))) < slack, message)


def play(t):
    left = t.state()["pane"]
    main_view(t)
    right = split(t, left)
    main_view(t)

    t.say("A narrow pane follows the finger to the edge")
    area = t.state()["area"]
    finger = hold(t, left)
    finger.by(0, 120)
    follows(t, left, finger, "It follows down")
    finger.to((area[0] + 30, finger.at[1]), .4)
    follows(t, left, finger, "It follows to the left edge")
    finger.to((area[0] + area[2] - 30, finger.at[1]), .4)
    follows(t, left, finger, "It follows to the right edge")
    t.shot("right-edge")
    finger.lift()
    t.settle(30)
    rects = t.state()["rects"]
    t.check(rects[f"t{left}"][0] > rects[f"t{right}"][0], "It lands on the side where the finger let go")

    t.say("The view moves while the finger is already down")
    left, right = right, left
    main_view(t)
    finger = hold(t, left)
    time.sleep(.2)  # The title takes the press only once no second finger can follow.
    t.action("Overview")
    time.sleep(.1)
    for move in ((0, 60), (30, 60), (-20, 60)):
        finger.by(*move)
        # A title keeps its height when the view shrinks, so allow half of it.
        follows(t, left, finger, "It stays under the finger", 16)
    t.shot("view-moved")
    finger.to(t.on_sheet(area[0] + area[2] * .95, area[1] + area[3] * .5), .4)
    follows(t, left, finger, "It stays under the finger over the other pane", 16)
    finger.lift()
    t.settle(30)
    rects = t.state()["rects"]
    t.check(rects[f"t{left}"][0] > rects[f"t{right}"][0], "It lands there too")

    t.say("A pane that typing enlarged")
    main_view(t)
    t.tap(f"pane-header-{left}")
    t.settle(30)
    t.type("echo hello")
    finger = hold(t, left)
    for move in ((-30, 60), (-30, 60), (20, 60)):
        finger.by(*move)
        follows(t, left, finger, "It stays under the finger")
    finger.to(t.find(f"pane-header-{left}").at(GRAB)).lift()
    t.settle(30)

    t.say("Into another tab")
    home = t.state()["tab"]
    other = new_tab(t)
    tap_tab(t, home)
    main_view(t)
    finger = hold(t, left)
    finger.to(t.find(f"tab-{other}").at(.5), .5)
    t.wait(lambda: t.state()["tab"] == other, "Holding it over a tab opens the tab", 3)
    finger.by(0, 160)
    finger.by(-20, 60)
    follows(t, left, finger, "It stays under the finger there")
    finger.lift()
    t.wait(lambda: left in t.tab_panes(other), "It moves into that tab")
