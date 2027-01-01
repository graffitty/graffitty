"""Click back to a terminal while the cursor is between blinks or hidden on blur."""
import sys

from harness import GFT

SETUP = {"client": """
[terminal]
cursor_color = "#ff00ff"
cursor_blink_interval_ms = 1800
"""}

PROGRAM = r"""import os, tty
tty.setraw(0)
with open("focus.log", "wb", buffering=0) as log:
    os.write(1, b"\033[2J\033[Hfocus probe\033[2 q\033[5;8H\033[?1004h\033[?25h")
    while True:
        data = os.read(0, 1)
        if data == b"\033":
            data += os.read(0, 1) + os.read(0, 1)
        log.write(data)
        os.write(1, b"\033[?2026h\033[?25l")
        if data not in (b"\033[O", b"h"):
            os.write(1, b"\033[?25h")
        os.write(1, b"\033[?2026l")
"""


def play(t):
    def cursor():
        box = t.find(f'terminal-surface-{t.state()["pane"]}').bounds
        pixels = t.pixels(t.capture(), box)
        return sum(n for n, (r, g, b) in pixels.getcolors(65536)
                   if r > 220 and g < 35 and b > 220) > 15

    log = t.home / "focus.log"
    t.open_tabs(3)
    t.select_tab(0)
    probe = t.home / "focus.py"
    probe.write_text(PROGRAM)
    t.type(f"cd '{t.home}' && '{sys.executable}' '{probe}'", enter=True)
    t.wait(lambda: "focus probe" in t.text(), "The program requests focus reports")
    # Ask for a blinking block before each mock. The focus probe uses a steady block.
    t.select_tab(1)
    t.type(f"printf '\\033[1 q'; '{GFT}' dev node-mock codex", enter=True)
    t.wait(lambda: "Ask Codex" in t.text(), "Codex mock starts")
    t.select_tab(2)
    t.type(f"printf '\\033[1 q'; '{GFT}' dev node-mock claude", enter=True)
    t.wait(lambda: "? for shortcuts" in t.text(), "Claude mock starts")
    for index, name in [(1, "codex"), (2, "claude")]:
        t.wait(cursor, "The active prompt has a painted cursor")
        t.wait(lambda: not cursor(), "Its cursor blinks off")
        t.select_tab(index)
        t.check(cursor(), f"{name} shows the cursor immediately on return")
        t.shot(name)
    # The first live scene can arrive before or after the first paint.
    pair = b"\x1b[O\x1b[I"
    for count in range(3):
        if count:
            t.select_tab(1)
        t.check(log.read_bytes() == pair * count + b"\x1b[O", "The hidden tab received focus-out once")
        t.select_tab(0)
        t.soon(lambda: log.read_bytes() == pair * (count + 1), "Exactly one loss and gain")
        t.soon(cursor, "The synchronized focus response restores the cursor without typing")
        if log.read_bytes() != pair * (count + 1):
            print("Focus reports received", log.read_bytes())
            break
    t.shot("probe")
    t.keys("h")
    t.wait(lambda: not cursor(), "The program can still hide the cursor deliberately")
    t.keys("s")
    t.wait(cursor, "Typing brings back the program's cursor")
    t.check(log.read_bytes() == pair * 3 + b"hs", "No duplicate reports")
