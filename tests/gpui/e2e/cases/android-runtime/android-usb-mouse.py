"""A real mouse, through Android: hover, all three buttons, a drag and the wheel.
Not covered: a trackpad's own gestures, the side buttons and a real USB mouse."""
import re
import runpy
from pathlib import Path

from _touch import TOUCH, calm, python, released

SETUP = TOUCH
PROGRAM = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/mouse-reporting.py"))["PROGRAM"]


def play(t):
    pane = t.state()["pane"]
    python(t, PROGRAM, "MOUSE_READY")
    calm(t)
    centre = lambda: t.find(f"terminal-surface-{pane}").at(.5, .7)
    reports = lambda: re.findall(r"MOUSE_\d+_[Mm]", t.text(pane).split("MOUSE_READY")[1].replace("\n", ""))
    seen = 0

    def new(*wanted):
        """Wait for the wanted reports, then give all since the last call."""
        nonlocal seen
        t.soon(lambda: set(wanted) <= set(reports()[seen:]), f"The program gets {', '.join(wanted)}")
        t.settle()
        fresh = reports()[seen:]
        seen += len(fresh)
        return fresh

    with t.usb_mouse() as mouse:
        t.say("Move the pointer over the terminal")
        mouse.move(centre())
        got = new("MOUSE_35_M")
        t.check(set(got) == {"MOUSE_35_M"}, f"Moving without a button only hovers ({set(got)})")

        t.say("Click with each button")
        for button, code in (("left", 0), ("middle", 1), ("right", 2)):
            mouse.click(button)
            got = new(f"MOUSE_{code}_M", f"MOUSE_{code}_m")
            t.check(got.count(f"MOUSE_{code}_M") == 1 and got.count(f"MOUSE_{code}_m") == 1, f"One {button} click arrives once ({got})")

        t.say("Drag, then turn the wheel both ways")
        x, y = centre()
        mouse.press()
        mouse.move((x + 40, y))
        mouse.release()
        got = new("MOUSE_0_M", "MOUSE_32_M", "MOUSE_0_m")
        t.check(got[0] == "MOUSE_0_M" and got[-1] == "MOUSE_0_m", f"The drag starts with a press and ends with a release ({got})")
        mouse.wheel(1)
        t.check("MOUSE_65_M" not in new("MOUSE_64_M"), "Turning the wheel up only scrolls up")
        mouse.wheel(-1)
        t.check("MOUSE_64_M" not in new("MOUSE_65_M"), "Turning the wheel down only scrolls down")
        t.shot("reports")
    t.keys("ctrl+c")
    released(t, pane)
