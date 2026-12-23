"""Six terminals print coloured Korean and Latin text at once: each keeps moving on
screen, all the output arrives, and the app never hangs.
Not covered: a real phone's limits of 50 ms for 95% of its frames and of half a
second for any pause. An emulator on a shared Mac is slower, so its times are printed
and only a pause of two seconds fails."""
import re
import time

from _phone import calm, main_view
from _touch import released, straight

TIMEOUT = 400
LINES, FRAMES = 10, 200
SOURCE = f"""import pathlib, time
print('READY', flush=True)
while not pathlib.Path('GO').exists(): time.sleep(.05)
for frame in range({FRAMES}):
    print('\\x1b[36m' + ('render %04d 한글 abcdefghijklmnopqrstuvwxyz\\n' % frame) * {LINES} + '\\x1b[0m', end='', flush=True)
    time.sleep(.05)
print('ALL_DONE', flush=True)
"""


def play(t):
    first = t.state()["pane"]
    t.say("Setup: six terminals in one tab, all in view")
    panes = [first]
    for index in range(5):
        t.action("NewPaneBelow" if index % 2 else "NewPaneRight")
        t.wait(lambda: len(t.tab_panes()) == index + 2 and t.state()["pane"] not in panes, "Another pane opens", quiet=True)
        calm(t)
        panes.append(t.state()["pane"])
    t.set_physics(False)
    t.gft("pane", "list")  # Learns the shell's access.
    t.set_tiling(False)
    calm(t)
    main_view(t)
    x, y, w, h = t.state()["area"]
    for index, pane in enumerate(panes):
        t.place(pane, x + (index % 2) * w / 2 + 2, y + (index // 2) * h / 3 + 2, w / 2 - 4, h / 3 - 4)
    source = SOURCE.replace("'GO'", repr(str(t.home / "go")))
    program = t.home / "load.py"
    program.write_text(source)
    for pane in panes:
        calm(t)
        main_view(t)
        t.tap(t.find(f"terminal-surface-{pane}").at(.5, .4))
        t.wait(lambda: t.state()["pane"] == pane, "A tap focuses the pane", quiet=True)
        straight(t, f"python3 {program}")
        t.wait(lambda: "READY" in t.text(pane), "The program is ready", 20, quiet=True)
    calm(t)
    main_view(t)
    t.shot("ready")

    t.say("All six print")
    (t.home / "go").touch()
    moves, last = dict.fromkeys(panes, 0), {}
    waits, start, drawn = [], time.monotonic(), t.state()["frames"]
    t.wait(lambda: moved(t, moves, last), "The output starts", quiet=True)
    while time.monotonic() - start < 9:
        asked = time.monotonic()
        moved(t, moves, last)
        waits.append(time.monotonic() - asked)
        time.sleep(.03)
    seconds, frames = time.monotonic() - start, t.state()["frames"] - drawn
    t.shot("printing")
    for pane in panes:
        t.wait(lambda: "ALL_DONE" in t.text(pane).replace("\n", ""), f"All output of t{pane} arrives", 60)
    waits.sort()
    print(f"    {frames / seconds:.0f} frames a second; answers took {waits[len(waits) * 95 // 100] * 1000:.0f} ms (95%), {waits[-1] * 1000:.0f} ms at most")
    t.check(frames >= 40 and min(moves.values()) >= len(waits) - 2, f"At least 40 frames ({frames}), and at each of {len(waits)} looks every terminal had moved on ({min(moves.values())})")
    t.check(waits[-1] < 2, f"The app never hung ({waits[-1]:.2f} s for its slowest answer)")
    t.check(all(rows(t, pane) == FRAMES for pane in panes), "Every printed line is in each terminal's history")
    released(t, first)


def moved(t, moves, last):
    """Count the terminals whose text went on since the last look."""
    now = t.state()["panes"]
    for pane in moves:
        if last.get(pane, now[str(pane)]["history"]) != now[str(pane)]["history"]:
            moves[pane] += 1
        last[pane] = now[str(pane)]["history"]
    return any(moves.values())


def rows(t, pane):
    """How many different `render` numbers the terminal has."""
    text = t.text(pane, scrollback=True).replace("\n", "")
    return len(set(re.findall(r"render (\d{4})", text)))
