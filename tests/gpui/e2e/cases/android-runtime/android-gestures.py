"""Every direct-touch step again, then Android's own keyboard: where the key strip
sits, the typing zoom above it, and Back."""
import runpy
import time
from pathlib import Path

from _phone import Gboard
from _touch import calm, grid, main_view, same_view

SETUP = {"client": "[effects.camera]\nzoom_mode = \"typing\"\nzoom = 1.15\n"}
TIMEOUT = 480
direct_touch = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/direct-touch.py"))["play"]


def play(t):
    direct_touch(t)
    pane = t.state()["pane"]
    t.say("Type on Android's keyboard")
    main_view(t)
    calm(t)
    tall, size = t.windows()[0]["bounds"][3], grid(t)
    board = Gboard(t).open()
    calm(t)
    window, strip = t.windows()[0]["bounds"], t.find("touch-keys").bounds
    top = min(key.bounds[1] for key in board.keys.values())
    t.check(window[3] < tall * .8, f"The app gives the keyboard its room ({tall:.0f} to {window[3]:.0f} points)")
    t.check(abs(strip[1] + strip[3] - window[3]) < 12 and strip[1] + strip[3] <= top + 1, "The key strip sits on top of the keyboard")
    t.check(grid(t)[0] == size[0] and grid(t)[1] < size[1], f"The terminal loses rows, not columns ({size} to {grid(t)})")
    saved, largest = t.state(), 0
    for letter in "echo typing":
        board.tap(letter)
        time.sleep(.05)
        largest = max(largest, t.state()["view"]["scale"])
    t.wait(lambda: "echo typing" in t.text(pane), "The letters reach the terminal")
    t.check(largest > saved["view"]["scale"] * 1.02, f"The view comes closer while typing (up to {largest:.2f})")
    t.shot("typing-on-android")
    t.check(same_view(saved, calm(t)), "Afterwards the view is exactly as before")
    t.keys("ctrl+c")
    board.close()
    t.wait(lambda: grid(t) == size and t.windows()[0]["bounds"][3] == tall, "Every row comes back")
