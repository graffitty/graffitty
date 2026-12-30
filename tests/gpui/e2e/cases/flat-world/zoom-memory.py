"""Zooming over Korean text leaves no letters behind in memory.

A fallback font draws its letters again for every size of a zoom.
"""
import re
import subprocess
import time

SETUP = {"client": '[effects]\nprofile = "off"\n'}
ROUNDS = 9


def play(t):
    def megabytes():
        time.sleep(1)
        shown = subprocess.run(["footprint", str(t.process.pid)], capture_output=True, text=True).stdout
        size, unit = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", shown).groups()
        return float(size) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[unit]

    t.say("Fill the terminal with many Korean letters")
    page = t.home / "korean.txt"
    letters = [chr(0xAC00 + 17 * i) for i in range(600)]
    page.write_text("\n".join("".join(letters[i:i + 30]) for i in range(0, 600, 30)) + "\nend-of-page\n")
    t.run(f"clear; cat {page}", expect="end-of-page")
    t.settle()
    t.move(t.find(f"terminal-surface-{t.state()['pane']}").at(.3, .3))

    t.say("Zoom in and out again and again")
    sizes = []
    for turn in range(ROUNDS):
        # Another distance each time, so every round passes sizes of its own.
        t.pinch(3 + turn / 7, steps=40)
        t.pinch(1 / (3 + turn / 7), steps=40)
        if turn in (2, ROUNDS - 1):
            sizes.append(megabytes())
    grown = sizes[1] - sizes[0]
    t.check(grown < 100, f"{ROUNDS - 3} more rounds add little memory ({sizes[0]:.0f} to {sizes[1]:.0f} MB)")
    t.settle()
    t.run("clear; echo still-$((40+2))", expect="still-42")
