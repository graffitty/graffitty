import sys
import time
from pathlib import Path

from _touch import TOUCH, Finger, clipboard, double_tap, released

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _defaults import Defaults  # noqa: E402

SETUP = TOUCH
ACCENT = (0xC6, 0xA0, 0xF6)
CUT, COPY, PASTE, ALL = (f"draft-menu-{n}" for n in range(4))


def hold(t, at):
    finger = Finger(t, at)
    time.sleep(.6)
    return finger


def handles(t):
    """The two handles' centres, left to right, by their colour."""
    x, y, w, h = t.find("multiline-box").bounds
    picture = t.capture(draw=True).convert("RGB")
    scale = picture.width / next(win["bounds"][2] for win in t.windows() if win["desktop"])
    box = [round(n * scale) for n in (x - 12, y, x + w + 12, y + h + 30)]
    part = picture.crop(box)
    spots = [(i % part.width, i // part.width) for i, c in enumerate(part.get_flattened_data()) if all(abs(a - b) < 6 for a, b in zip(c, ACCENT))]
    groups = []
    for px, py in sorted(spots):
        near = next((g for g in groups if px - g[-1][0] <= 3), None)
        near.append((px, py)) if near else groups.append([(px, py)])
    groups = [g for g in groups if g[-1][0] - g[0][0] > 8 * scale]  # Not the caret.
    return [((sum(p[0] for p in g) / len(g) + box[0]) / scale, (sum(p[1] for p in g) / len(g) + box[1]) / scale) for g in groups]


def play(t):
    first = t.state()["pane"]
    with Defaults(t) as defaults:
        boxes(t, defaults)
    released(t, first)


def boxes(t, defaults):
    text = lambda: t.state()["editor"]["text"]
    shows = lambda want, message: t.wait(lambda: text() == want, message, 3)
    pill = lambda: t.wait(lambda: t.has("draft-menu"), "The pill opens")
    defaults.value("environment")
    t.settle()
    x, y, w, _ = t.find("environment-lines").visible
    line = lambda n: y + 8 + 18 * n

    t.say("Hold an empty box")
    clipboard(t, "NAME=one\nSECOND=two words")
    hold(t, (x + 30, line(0))).lift()
    pill()
    t.settle()
    t.shot("empty")
    t.check(t.has(CUT) and not t.has(COPY), "Only Paste is in it")
    t.tap(CUT)
    shows("NAME=one\nSECOND=two words", "It pastes both lines")

    t.say("Tap to place the caret")
    t.tap((x + w - 10, line(0)))
    t.type("!")
    shows("NAME=one!\nSECOND=two words", "The caret goes to the tapped line's end")
    t.keys("backspace")

    t.say("Hold a word")
    hold(t, (x + 12, line(0))).lift()
    pill()
    t.settle()
    t.shot("word")
    ends = handles(t)
    t.need(len(ends) == 2, f"Both ends have a handle ({ends})")
    clipboard(t, "")
    t.tap(COPY)
    t.wait(lambda: clipboard(t), "Copy copies", quiet=True)
    copied = clipboard(t)
    t.check(copied and "NAME=one".startswith(copied), f"It is the held word ({copied!r})")
    t.wait(lambda: not t.has("draft-menu"), "The pill closes")
    t.settle()
    t.check(not handles(t), "The handles go with it")

    t.say("Drag the end handle to the second line")
    hold(t, (x + 12, line(0))).lift()
    pill()
    t.settle()
    end = handles(t)[1]
    finger = Finger(t, end)
    finger.to((x + w - 20, end[1] + 18)).lift()
    pill()
    t.settle()
    t.shot("both-lines")
    clipboard(t, "")
    t.tap(CUT)
    t.wait(lambda: clipboard(t) == "NAME=one\nSECOND=two words", "The selection reached the end, and Cut takes it")
    shows("", "The box is empty")

    t.say("Select All, then type over it")
    t.type("A=1\nB=2")
    double_tap(t, (x + 8, line(0)))
    hold(t, (x + 8, line(0))).lift()
    pill()
    t.settle()
    t.tap(ALL)
    t.settle()
    t.need(t.has("draft-menu") and not t.has(ALL), "Cut, Copy and Paste stay")
    t.type("C=3")
    shows("C=3", "The keyboard replaces what the finger selected")
    t.wait(lambda: not t.has("draft-menu"), "Typing closes the pill")
