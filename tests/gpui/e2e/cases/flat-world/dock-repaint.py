"""Track a quiet shell's wrapped line and a slow full-screen repaint independently."""
import time
from PIL import ImageChops

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}

PROGRAM = r"""
import os, signal, time
from pathlib import Path
def draw(*_):
    cols = os.get_terminal_size().columns
    with Path(__file__).with_suffix(".log").open("a") as log:
        print(time.monotonic(), cols, file=log)
    colour = "255;0;0" if cols == NARROW else "0;255;0"
    print("\033[?25l\033(B\033[m\033[03J", end="", flush=True)
    deadline = time.monotonic() + 5
    while Path(__file__).with_suffix(".hold").exists() and time.monotonic() < deadline:
        time.sleep(.01)
    time.sleep(.015)
    print("\033[?2026h\033[H\033[2J", end="", flush=True)
    time.sleep(.020)
    line = f"\033[48;2;{colour}m{' '*cols}\033[0m"
    print(f"\033[3;1H{line}", end="", flush=True)
    time.sleep(.020)
    print(f"\033[6;1H{line}\033[?2026l", end="", flush=True)
print("\033[?1049h\033[?25l", end="")
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
"""


def marks(picture):
    r, g, b = picture.convert("RGB").split()
    line = ImageChops.subtract(ImageChops.darker(r, b), g).point(lambda v: 255 if v > 120 else 0)
    # Sample the full-width bands away from the moving sidebar and its icons.
    def band(a, other):
        mask = ImageChops.subtract(a, other).point(lambda v: 255 if v > 150 else 0)
        return mask.crop((mask.width // 2, mask.height // 2, mask.width, mask.height)).getbbox()
    return line.getbbox(), band(r, ImageChops.lighter(g, b)), band(g, ImageChops.lighter(r, b))


def play(t):
    t.set_world("flat-2d")
    t.ask("resize", width=920, height=560)
    t.settle()
    t.double_click(t.find("dock-sidebar-edge-0").at())
    top = t.settle()["pane"]
    bottom = t.split(top, "split_down")
    narrow = t.settle()["panes"][str(bottom)]["columns"]
    script = t.home / "repaint.py"
    script.write_text(PROGRAM.replace("NARROW", str(narrow)))
    t.type_into(bottom, f"python3 {script}")
    t.type_into(top, rf"clear; printf '\033[38;2;255;0;255m%s\033[0m\n' {'W' * (narrow + 6)}; cat")
    t.wait(lambda: all(marks(t.capture(draw=True))[:2]), "Both panes paint their marks")
    t.settle()

    for action in ("hide", "show", "fold", "unfold"):
        grows = action in ("hide", "fold")
        if action in ("fold", "unfold"):
            t.click("dock-sidebar-edge-0")
        old = t.settle()
        before = marks(t.capture(draw=True, shrink=2))
        log = script.with_suffix(".log")
        log.write_text("")
        frames = []
        end = None
        start = time.monotonic()
        if action in ("hide", "show"):
            t.keys("cmd+b")
        else:
            t.press(clicks=2)
            t.release(clicks=2)
        while time.monotonic() - start < 2:
            pic = t.capture(draw=True, shrink=2)
            ms = round((time.monotonic() - start) * 1000)
            state = t.state()
            cols = state["panes"][str(bottom)]["columns"]
            frames.append((ms, cols, "slide" in state["moving"], pic))
            if not frames[-1][2] and any(moving for _, _, moving, _ in frames):
                end = end or ms
            if end and ms >= end + 120:
                break
        t.settle()
        final = marks(t.capture(draw=True, shrink=2))
        height = lambda box: box[3] - box[1] if box else 0
        t.need(abs(height(final[0]) - height(before[0])) > 3, "The shell line changes its wrapping")
        index = 2 if grows else 1
        t.need(final[index] and before[3 - index], "The program changed colour for its new size")
        values = [marks(pic) for _, _, _, pic in frames]
        def first(predicate):
            return next((ms for (ms, _, _, _), boxes in zip(frames, values) if predicate(boxes)), None)
        grid = next((ms for ms, cols, _, _ in frames if cols != old["panes"][str(bottom)]["columns"]), None)
        shell = first(lambda boxes: abs(height(boxes[0]) - height(final[0])) <= 1)
        tui = first(lambda boxes: boxes[index])
        # State follows capture. It can already say "landed" while the
        # picture still shows the edge moving. Time the actual landing.
        end = next((ms for (ms, _, moving, _), (line, _, _) in zip(frames, values)
                    if not moving and line and abs(line[0] - final[0][0]) <= 1), None)
        t.need(end, "The tile moves and lands")
        origins = [line[0] for line, _, _ in values if line]
        sign = -1 if grows else 1
        t.check(len(set(origins)) >= 3 and all(sign * (b - a) >= -1 for a, b in zip(origins, origins[1:])),
                "The line moves with the tile without reversing")
        edge = min(before[3 - index][2], final[index][2])
        t.check(all((red or green) and (red or green)[2] >= edge - 2 for _, red, green in values),
                "The full-width bands cover the moving tile to the right edge")
        changes = [entry.split() for entry in log.read_text().splitlines()]
        t.need(len(changes) == 1, f"{action} sends exactly one resize to the program")
        signal_ms = round((float(changes[0][0]) - start) * 1000)
        t.say(f"{action} in ms from input, SIGWINCH {signal_ms}, grid {grid}, shell {shell}, program {tui}, landing {end}")
        t.check(grid is not None and signal_ms < end and grid < end, "The terminal resizes during the toggle")
        wraps = [abs(height(boxes[0]) - height(final[0])) <= 1 for boxes in values]
        colours = [bool(boxes[index]) for boxes in values]
        t.check(wraps == sorted(wraps) and colours == sorted(colours), "Neither pane switches back")
        t.check(all(line and bool(red) != bool(green) and abs(height(red or green) - height(final[index])) <= 1
                    for line, red, green in values), "No blank, partial or mixed redraw")
        for name, at in (("shell", shell), ("program", tui)):
            # Hiding accelerates. Even in the last fifth of elapsed time
            # most of the distance can remain. Require two 20 ms steps
            # of lead and visible travel beyond the final 3-point snap.
            early = any(ms == at and line and abs(line[0] - final[0][0]) > 3
                        for (ms, _, _, _), (line, _, _) in zip(frames, values))
            t.check(early and end - at >= 40,
                    f"{action} shows the {name} well before landing")
        for i in sorted({0, len(frames) // 2, len(frames) - 1} |
                        {i for i, (ms, _, _, _) in enumerate(frames) if ms in (shell, tui)}):
            path = f"{action}-{frames[i][0]}.png"
            frames[i][3].save(t.folder / path)
            t.shots.append(path)

    # A full-screen program may keep the old grid past landing. Block its
    # actual repaint so this test samples the fallback, regardless of load.
    gate = script.with_suffix(".hold")
    gate.touch()
    try:
        t.keys("cmd+b")
        t.wait(lambda: t.state()["area"][0] == 0 and "slide" not in t.state()["moving"],
               "The wider tile lands while the program is waiting")
        landed = t.capture(draw=True, shrink=2)
        _, red, green = marks(landed)
        t.check(red and not green and red[2] >= final[1][2] - 2,
                "The held bands cover the right edge after landing")
        landed.save(t.folder / "waiting.png")
        t.shots.append("waiting.png")
    finally:
        gate.unlink()
    t.wait(lambda: marks(t.capture(draw=True, shrink=2))[2], "The delayed program repaints after landing")
