"""Pause only the guarded windowless child for longer than a dot's lifetime."""
import signal
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "integration"))
from _tty import Tty  # noqa: E402

SETUP = {"client": """[effects]
disabled = ["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof", "sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.gloss", "sheet.shadow", "lighting", "pane_zoom", "cursor_trail"]
[effects.terminal.typing_particles]
preset = "dots"
amount = 64
scale = 2.0
[terminal]
cursor_blink = "off"
"""}


def play(t):
    tty = Tty(t)
    tty.write("\x1b[2J\x1b[11;31H")
    region = tty.box(8, 1, 45, 20)
    rest = t.still(region)
    t.keys("a")
    t.wait(lambda: t.changed(rest, region) > .0001, "Typing draws dots")
    try:
        t.process.send_signal(signal.SIGSTOP)
        time.sleep(1.05)  # This gap is the test stimulus. All dots live at most .9 s.
    finally:
        t.process.send_signal(signal.SIGCONT)
    after = t.capture(draw=True)
    after.save(t.folder / "resume.png")
    t.shots.append("resume.png")
    t.check(t.changed(rest, region, after) > .0001, "Dots survive the first frame after a long gap")
    t.soon(lambda: t.changed(rest, region) == 0, "Dots expire on subsequent frames", 6)
    tty.finish()
