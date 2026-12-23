"""What is behind a translucent panel is blurred. A radius of 0 leaves it sharp,
and hiding or docking a floating panel takes its blur away with it.

GPUI only: it has no shared scenario."""
import sys
from pathlib import Path

sys.path[:0] = [str(Path(__file__).parents[1] / name) for name in ("android-runtime", "android-simulated")]
from _dock import carry, panel, place, widen  # noqa: E402
from _touch import python  # noqa: E402

# Fills the terminal with hard black and white edges, at any size.
STRIPES = """import os, signal, time
def draw(*_):
    columns, rows = os.get_terminal_size()
    line = ("\\x1b[47m  \\x1b[40m  " * columns)[:columns // 4 * 14]
    print("\\x1b[?25l\\x1b[H" + "\\r\\n".join([line + "\\x1b[0m"] * (rows - 1)) + "\\r\\nSTRIPES READY\\x1b[K", end="", flush=True)
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    time.sleep(1)
"""

CLIENT = """
[terminal]
cursor_blink = "off"
[effects]
profile = "off"
[mods.agents]
background_opacity = 0.3
background_blur = true
background_blur_radius = {0}
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Blur fixture"
"""
SETUP = {"args": ["--touch-controls"], "client": CLIENT.format(12)}


def contrast(t, box):
    """How hard the edges in a part of the window are: the biggest steps between neighbours."""
    part = t.pixels(t.capture(draw=True), box).convert("L")
    data, width = part.load(), part.width
    steps = sorted((abs(data[x, y] - data[x + 1, y]) for y in range(0, part.height, 3) for x in range(width - 1)), reverse=True)
    return sum(steps[:len(steps) // 50]) / max(1, len(steps) // 50)


def stripes(t):
    python(t, STRIPES, "STRIPES READY")
    t.settle()


def inside(t):
    """The lower half of the floating panel, below its rows."""
    _, x, y, w, h = place(t, "agents")
    return x + 20, y + h * .6, w - 40, h * .3


def floating(t):
    t.settle()
    if place(t, "agents")[0] != "floating":
        if not t.has(f"dock-title-{panel(t, 'agents')}"):
            widen(t, 150)
        width, height = t.state()["size"]
        carry(t, "agents", (width * .6, t.state()["area"][1] + 60))
    t.need(place(t, "agents")[0] == "floating", "The Agents panel floats over the terminal")
    return inside(t)


def play(t):
    t.allow_message("Blur fixture")
    stripes(t)
    t.say("A floating panel over sharp stripes")
    box = floating(t)
    number = panel(t, "agents")
    blurred = contrast(t, box)
    t.shot("blurred")

    t.say("Hide it, then show it")
    t.action("ToggleSidePanels")
    t.wait(lambda: not t.has(f"inline-panel-{number}"), "The panel hides")
    t.settle()
    sharp = contrast(t, box)
    t.shot("hidden")
    t.check(sharp > 40 and blurred < sharp / 3, f"The stripes were blurred behind it, and are sharp without it ({blurred:.0f}, {sharp:.0f})")
    t.action("ToggleSidePanels")
    t.wait(lambda: t.has(f"inline-panel-{number}"), "It returns")
    t.settle()
    t.check(contrast(t, inside(t)) < sharp / 3, "So does its blur")
    box = inside(t)
    carry(t, "agents", (6, t.state()["area"][1] + 200))
    t.need(place(t, "agents")[0] == "docked", "It is docked again")
    t.check(contrast(t, box) > sharp * .7, "Docking it leaves no blur where it was")

    t.say("The Messages panel over the stripes")
    t.menu("Refused setting")
    t.wait(lambda: t.has("message-history"), "The Messages panel opens")
    t.settle()
    x, y, w, h = t.find("message-history").bounds
    band = x + w * .5, y + h * .5, w * .3, h * .4  # Below its one message.
    t.pan(0, 270, start=(x + w / 2, y - 200))
    t.settle()
    behind = contrast(t, band)
    t.shot("messages")
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("dismiss-messages"), "Dismiss closes it", quiet=True)
    t.settle()
    open_ = contrast(t, band)
    t.shot("messages-closed")
    t.check(open_ > 40 and 0 < behind < open_ / 3, f"The stripes show through it, blurred ({behind:.0f}, {open_:.0f} without it)")

    t.say("A radius of 0")
    t.relaunch(CLIENT.format(0))
    box = floating(t)
    clear = contrast(t, box)
    t.shot("radius-0")
    t.check(clear > blurred * 2, f"The stripes stay sharp behind the panel ({clear:.0f}, blurred {blurred:.0f})")
