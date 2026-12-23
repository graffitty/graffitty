"""The floating buttons stay above a floating panel: they are drawn over it,
take the tap, and leave the keyboard where it was. Dialogs are not covered.

GPUI only: it has no shared scenario."""
import sys
import time
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "android-runtime"))
from _dock import carry, panel, place, widen  # noqa: E402
from _touch import KEYBOARD, TEXT_SIZE, TOUCH, Finger  # noqa: E402

CLIENT = '[terminal]\ncursor_blink = "off"\n[effects]\nprofile = "off"\n'
SETUP = {**TOUCH, "client": CLIENT}


def icon(t):
    """The bright strokes on the keyboard button."""
    x, y, w, h = t.find(KEYBOARD).bounds
    part = t.pixels(t.capture(draw=True), (x + w * .25, y + h * .25, w * .5, h * .5)).convert("L")
    return sum(part.histogram()[200:]) / (part.width * part.height)


def cover(t):
    """Float the Agents panel, and put it under the keyboard button."""
    if not t.has(f"dock-title-{panel(t, 'agents')}") and place(t, "agents")[0] == "docked":
        widen(t, 150)
    width, height = t.state()["size"]
    if place(t, "agents")[0] != "floating":
        carry(t, "agents", (width * .5, height * .2))
    _, x, y, w, h = place(t, "agents")
    bx, by = t.find(KEYBOARD).at() if t.has(KEYBOARD) else (width * .6, height * .5)
    carry(t, "agents", (bx, by - h * .5))
    _, x, y, w, h = place(t, "agents")
    t.need(x < bx < x + w and y + 30 < by < y + h, "The Agents panel lies under the keyboard button")
    return bx, by


def play(t):
    pane = t.state()["pane"]
    t.say("Move the keyboard button to the middle")
    finger = Finger(t, KEYBOARD)
    time.sleep(.45)  # The hold that unlocks a floating button.
    width, height = t.state()["size"]
    finger.to((width * .6, height * .5)).lift()
    t.settle()
    alone = icon(t)
    t.need(alone > .02, "Its icon is drawn")

    t.say("Put a floating panel over it")
    cover(t)
    t.settle()
    t.shot("over-panel")
    t.check(icon(t) > alone * .9, f"The button is drawn over the panel ({icon(t):.3f}, {alone:.3f} alone)")
    before = place(t, "agents")
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "A tap opens the keys")
    t.check(place(t, "agents")[0] == "floating" and t.state()["pane"] == pane, "The panel did not take it")
    t.run("echo KEYS-$((40+2))", pane, "KEYS-42")
    t.tap(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "Another tap closes them")
    t.settle()
    t.check(place(t, "agents") == before, "The panel stays where it was")
    t.click(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "A mouse click works too")
    t.click(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "And again", quiet=True)

    t.say("Without the button, the panel gets the touch")
    t.relaunch(CLIENT + '[touch]\nbuttons = ["text_size"]\n')
    t.need(not t.has(KEYBOARD) and t.has(TEXT_SIZE), "Only the text size button is left")
    x, y = cover_title(t)
    t.tap((x, y))
    t.wait(lambda: place(t, "agents")[4] < 40, "A tap on its title there folds it")
    t.check(not t.has("touch-keys"), "No keys open")


def cover_title(t):
    """Put the panel's title where the keyboard button was."""
    width, height = t.state()["size"]
    if place(t, "agents")[0] != "floating":
        if not t.has(f"dock-title-{panel(t, 'agents')}"):
            widen(t, 150)
    carry(t, "agents", (width * .6, height * .5))
    t.need(place(t, "agents")[0] == "floating", "The panel floats there")
    return t.find(f"inline-title-{panel(t, 'agents')}").at(.4)
