"""Ligatures, Unicode, copying what is shaped, a missing font and a new size.
Ported from Windows replays: Windows itself is not covered."""
import time

from _fonts import BUNDLED, SYSTEM, cells, grid, ink, metrics, request, use
from _tty import Tty, copied

SETUP = {"client": '[effects]\nprofile = "off"\n'}
OPERATORS, UNICODE = "a != b -> c === d", "Ω 한글 é"


def play(t):
    tty = Tty(t)
    pane = tty.pane
    text = f"\x1b[?25l\x1b[2J\x1b[2;1H{OPERATORS}\x1b[3;1H{UNICODE}\x1b[5;1He\u0301\x1b[6;1H\u00e9\x1b[8;1H\x1b[?2027h👩‍💻\x1b[?2027l"  # Mode 2027 joins them.

    def select(row, columns, start=0):
        t.click(tty.cell(40, 9.5))
        t.drag(tty.cell(start + .1, row + .5), tty.cell(start + columns - .1, row + .5))
        return copied(t)

    t.say("Ligatures off and on, with the bundled font file")
    regular = str(BUNDLED / "JetBrainsMonoNerdFont-Regular.ttf")
    use(t, paths=[regular], ligatures=False, size=20)
    tty.write(text, OPERATORS)
    off, at = t.shot("ligatures-off"), grid(t, pane)
    use(t, ligatures=True)
    on = t.shot("ligatures-on")
    t.check(grid(t, pane) == at, "Ligatures change no grid")
    for name, column, width in (("!=", 2, 2), ("->", 7, 2), ("===", 12, 3)):
        t.check(t.changed(off, tty.box(column, 1, width), on) > .03, f"{name} is drawn as one sign")
    t.check(all(t.changed(off, tty.box(column, 1), on) == 0 for column in (0, 5, 10, 16)), "The letters around them stay the same, in the same cells")
    t.check(t.changed(off, tty.box(0, 2, 8), on) == 0, "So does the other text")

    t.say("Copy shaped text")
    t.check((got := select(1, 17)) == OPERATORS, f"The original characters are copied ({got!r})")
    t.shot("shaped-selection")
    t.check((got := select(2, 8)) == UNICODE, f"So are Greek, Korean and an accent ({got!r})")
    t.check((got := select(4, 1)) == "e\u0301", f"A separate accent stays separate ({got!r})")
    t.click(tty.cell(40, 9.5))
    t.settle()
    now = t.shot("unicode")
    t.check(cells(t, tty, now, 0, 4).tobytes() == cells(t, tty, now, 0, 5).tobytes(), "Though both forms of é look the same")
    t.check(ink(cells(t, tty, now, 0, 7, 2)) > .15 and ink(cells(t, tty, now, 3, 7, 5)) == 0, "A joined emoji is one picture, two cells wide")
    tty.write("\x1b[2 q\x1b[?25h\x1b[5;1H")
    one = t.capture()
    tty.write("\x1b[6;1H")
    two = t.shot("cursor-on-accent")
    t.check(cells(t, tty, one, 0, 4).tobytes() == cells(t, tty, two, 0, 5).tobytes() != cells(t, tty, now, 0, 4).tobytes(),
            "The cursor over them looks the same too")
    tty.write("\x1b[?25l")

    t.say("Choose an installed family")
    before = t.capture()
    use(t, family="Menlo", paths=[])
    menlo = t.shot("menlo")
    t.check(t.changed(before, tty.box(0, 1, 17), menlo) > .03, "The letters take another shape")
    t.check(all(ink(cells(t, tty, menlo, c, 2, w)) > .05 for c, w in ((0, 1), (2, 2), (4, 2), (7, 1))), "Greek, Korean and the accent still show")

    t.say("Choose a font file that is missing")
    size, cell, before = grid(t, pane), metrics(t, pane), t.capture()
    t.allow_message("recovery.ttf")
    message = request(t, paths=["/missing/recovery.ttf"])
    t.check(message and "recovery.ttf" in message, f"The dialog says which file ({message})")
    t.check(any("recovery.ttf" in m["text"] for m in t.state()["messages"]), "Messages keeps it")
    if t.has("dismiss-messages"):
        t.click("dismiss-messages")
        t.settle()
    t.check(grid(t, pane) == size and metrics(t, pane) == cell, "The grid and its cells are as before")
    t.move(2, t.state()["size"][1] / 2)
    t.check(t.changed(before, tty.box(0, 1, 40, 8)) == 0, "The working font still shows")

    t.say("Correct it, with another size")
    use(t, paths=[str(SYSTEM / "Supplemental/Courier New.ttf")], size=26)
    t.shot("recovered")
    t.check(metrics(t, pane) > cell, f"The cells grow ({cell} to {metrics(t, pane)})")
    t.check(tty.size() == grid(t, pane) != size, f"The program's own size is the drawn grid ({tty.size()}, {grid(t, pane)})")
    t.say("Change the size with the keyboard")
    t.move(t.find(f"terminal-surface-{pane}"))
    old = grid(t, pane)
    t.keys("cmd+=")
    t.wait(lambda: grid(t, pane) != old, "The grid follows")
    t.settle()
    t.check(tty.size() == grid(t, pane), "And so does the program's size")
    t.check(tty.received == "", f"No key or click reached the program ({tty.received!r})")
    tty.finish()
    time.sleep(.2)  # The program puts the shell's terminal mode back.
    t.run("echo FONT_$((1+1))", expect="FONT_2")
