"""One Windows page notch uses the terminal's dimensions."""
from _tty import Tty

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane = t.state()["pane"]
    tty = Tty(t, pane)
    columns, rows = tty.size()

    def page(dy, dx=0):
        x, y = tty.cell(4.5, 4.5)
        t.move((x, y))
        t.send(dict(type="scroll", x=x, y=y, dx=dx, dy=dy, lines=True, page=True, phase="wheel"))

    tty.write("history\r\n" * (rows * 4))
    page(1)
    scroll = lambda: t.state()["panes"][str(pane)]["scroll"]
    t.soon(lambda: scroll() == rows, "History moves one viewport")
    page(-1)
    t.soon(lambda: scroll() == 0, "History returns to live output")
    tty.write("\x1b[?1049h\x1b[?1007h\x1b[?1l")
    page(-1)
    tty.got("\x1b[B" * rows, "Alternate scrolling sends a page of arrows")
    tty.write("\x1b[?1000h\x1b[?1006h")
    since = len(tty.received)
    page(1, 1)
    tty.got("\x1b[<64;5;5M" * rows + "\x1b[<66;5;5M" * columns, "Tracking receives both bounded axes", since)
    tty.write("\x1b[?1000l\x1b[?1006l\x1b[?1049l")
    tty.finish()
