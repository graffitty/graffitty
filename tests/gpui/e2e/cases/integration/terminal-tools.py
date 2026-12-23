"""Search, copy mode, Quick Select and Copy Last Output, over a program that
reads raw input. Ported from a Windows replay: Windows and its clipboard are
not covered."""
from _tty import Tty, clipboard, copied

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\nselection_background = "#0000ff"\nselection_foreground = "none"\n'}
URL = "https://example.test/tools"


def play(t):
    tty = Tty(t)
    scroll = lambda: t.state()["panes"][str(tty.pane)]["scroll"]
    history = "".join(f"history {i}\r\n" for i in range(65))
    tty.write(f"\x1b[2J\x1b[Hneedle oldest\r\nneedle recent\r\n{history}\x1b[10;1H\x1b[2KTOOLS_READY\x1b[12;1H\x1b[2K{URL}\x1b[10;1H", URL)
    t.settle()

    def blue(picture, row, columns=30):
        """The columns of a row with the selection's background."""
        color = lambda c: t.pixels(picture, tty.box(c + .02, row + .02, .1, .06)).resize((1, 1)).getpixel((0, 0))
        return [c for c in range(columns) if color(c)[2] > 180 and max(color(c)[:2]) < 60]

    t.say("Search for a word far up in the output")
    footer = tty.box(0, t.state()["panes"][str(tty.pane)]["rows"] - 1, 40)
    before = t.capture()
    t.menu("Find…")
    t.type("needle", enter=True)
    t.soon(lambda: scroll() > 30, "The view scrolls back to the match")
    t.settle()
    t.move(t.find(f"terminal-surface-{tty.pane}").at())  # The scroll bar shows under the pointer.
    t.soon(lambda: t.has("terminal-scroll-bar"), "The scroll bar shows the place")
    t.shot("search")
    t.check(t.changed(before, footer) > .02, "The bottom row shows the query and its matches")
    t.check(copied(t) == "needle", "Edit > Copy gives the match")
    t.ask("clipboard", text="")
    recent = scroll()
    t.keys("cmd+c")
    t.soon(lambda: clipboard(t) == "needle", "So does Command+C")
    t.menu("Find…")
    t.type("needle", enter=True)
    t.type("N")
    t.settle()
    t.check(scroll() >= recent, "The previous match is at or above the first one")
    t.ask("clipboard", text="")
    t.keys("cmd+c")  # This also leaves the mode.
    t.soon(lambda: clipboard(t) == "needle", "Copy gives it too")
    t.action("ScrollBottom")
    t.soon(lambda: scroll() == 0, "Leaving returns to the live output")
    t.settle()

    t.say("Select TOOLS in copy mode")
    t.menu("Copy Mode")
    t.type("vllll")
    t.settle()
    picture = t.shot("copy-mode")
    t.check(blue(picture, 9)[:5] == [0, 1, 2, 3] + blue(picture, 9)[3:][1:2] and len(blue(picture, 9)) in (4, 5),
            f"The highlight covers TOOLS, up to the cursor on its last letter ({blue(picture, 9)})")
    t.ask("clipboard", text="")
    t.keys("enter")
    t.soon(lambda: clipboard(t) == "TOOLS", "Enter copies exactly TOOLS")
    since = len(tty.received)
    t.type("z")
    tty.got("z", "Copy mode is over: keys reach the program again", since)

    t.say("Quick Select the link")
    since = len(tty.received)
    plain = t.capture()
    t.action("QuickSelect")
    t.settle()
    picture = t.shot("quick-select")
    gold = sum(r > 180 and g > 140 and b < 130 for r, g, b in t.pixels(picture, tty.box(0, 11, 2)).getdata())
    t.check(gold > 40, f"A gold label stands on the link ({gold} pixels)")
    t.check(t.changed(plain, tty.box(0, 9, 12), picture) < .2, "Other text has none")
    t.type("a")
    t.soon(lambda: clipboard(t) == URL, "The lowercase label copies the exact link")
    tty.got("", "The label does not reach the program", since)
    t.action("QuickSelect")
    t.type("A")
    tty.got(URL, "The uppercase label pastes the link", since)

    t.say("Copy the last command's output")
    mark = lambda kind: f"\x1b]133;{kind}\x1b\\"
    tty.write(f"\x1b[2J\x1b[H{mark('A')}$ {mark('B')}command\r\n{mark('C')}ONLY_MARKED_OUTPUT\r\n{mark('D;0')}{mark('A')}$ {mark('B')}", "ONLY_MARKED_OUTPUT")
    t.action("CopyLastOutput")
    t.soon(lambda: clipboard(t).strip() == "ONLY_MARKED_OUTPUT", "It has no prompt and no command")
    t.shot("last-output")
    tty.got(URL, "Search, copy mode and arrow keys never reached the program", since)
    t.check(tty.received[:since] == "z", f"Nothing did before either, except the key typed on purpose ({tty.received[:since]!r})")
    tty.finish()
