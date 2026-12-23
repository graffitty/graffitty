"""The - + pill and the Ctrl shortcuts size the focused terminal's text, or zoom the page of a browser.

Moving the pill without resizing text is in android-touch-ui.

Not covered: keyboards of phone makers; this one is Gboard."""
import _browser  # First: it makes the server write down its video.
from _browser import Page, serve, terminal
from _phone import Gboard
from _touch import TEXT_SIZE, beside, calm, key, key_look, released, split

from _tty import Tty

TIMEOUT = 400
# The page tries to keep every key for itself.
PAGE = "<!doctype html><title>Zoom</title><body style='margin:0;background:#20c040'><script>document.onkeydown=e=>e.preventDefault()</script>"


def play(t):
    first = t.state()["pane"]
    second = split(t, first, beside(t))
    font = lambda pane: t.state()["metadata"][str(pane)]["font_size"]
    smaller, larger = (lambda: t.tap(t.find(TEXT_SIZE).at(.25))), (lambda: t.tap(t.find(TEXT_SIZE).at(.75)))
    base, other = font(second), font(first)

    t.say("The pill sizes the focused terminal")
    calm(t)
    tab = t.find("tab-1").bounds
    label = lambda: t.pixels(t.capture(), (tab[0] + 8, tab[1] + 6, 100, 22)).tobytes()
    words = label()
    x, y, w, h = t.find(TEXT_SIZE).bounds
    t.check(abs(w - 104) < 1 and abs(h - 52) < 1, f"Minus and plus are one pill, 104 by 52 ({w:.0f} by {h:.0f})")
    larger()
    t.wait(lambda: font(second) > base, "Plus makes its text larger")
    step = font(second) - base
    calm(t)
    t.shot("larger")
    t.check(font(first) == other, "The other terminal keeps its size")
    t.check(label() == words, "The tab's label keeps its size")
    smaller()
    t.wait(lambda: font(second) == base, "Minus makes it as before")

    t.say("Ctrl shortcuts, as a keyboard sends them")
    size = base
    for codes, change in ((("CTRL_LEFT", "EQUALS"), step), (("CTRL_LEFT", "SHIFT_LEFT", "EQUALS"), step), (("CTRL_LEFT", "PLUS"), step), (("CTRL_LEFT", "MINUS"), -step)):
        size += change
        t.key(*codes)
        t.wait(lambda: font(second) == size, f"{' + '.join(codes)} makes one step")
    t.key("CTRL_LEFT", "0")
    t.wait(lambda: font(second) == base, "Ctrl + 0 returns to the usual size")

    t.say("The strip's Ctrl, then a sign on the on-screen keyboard")
    board = Gboard(t).open()
    rest = key_look(t, "ctrl")
    board.page("Symbol keyboard")
    more = not board.has("Equals", "=")
    if more:
        board.page("More symbols")
    key(t, "ctrl")
    t.wait(lambda: key_look(t, "ctrl") != rest, "Ctrl is held", quiet=True)
    t.tap(board.has("Equals", "="))
    t.wait(lambda: font(second) == base + step, "Ctrl and = make one step")
    if more:
        board.page("Symbols", "Symbol keyboard")
    key(t, "ctrl")
    t.tap(board.has("Plus", "+"))
    t.wait(lambda: font(second) == base + 2 * step, "Ctrl and + make another")
    key(t, "ctrl")
    t.tap(board.has("0"))
    t.wait(lambda: font(second) == base, "Ctrl and 0 return to the usual size")
    board.page("Letter keyboard")

    t.say("What a program receives")
    program = Tty(t)
    key(t, "ctrl")
    board.tap("u")
    t.wait(lambda: key_look(t, "ctrl") == rest, "Ctrl is released after one key", quiet=True)
    board.tap("u")
    t.key("CTRL_LEFT", "U")
    program.got("\x15u\x15", "The strip's Ctrl+U, a plain u, a keyboard's Ctrl+U")
    program.finish()
    board.close()

    t.say("In a browser they zoom the page")
    terminal(t, first)
    page = Page.open(t, first, serve(t, zoom=PAGE) + "/zoom.html")
    fonts = font(first), font(second)
    ratio = lambda: page.eval("devicePixelRatio")
    usual = ratio()
    larger()
    t.wait(lambda: ratio() > usual * 1.02, "Plus zooms in")
    t.shot("page-larger")
    smaller()
    t.wait(lambda: abs(ratio() - usual) < .001, "Minus zooms out again")
    for codes in (("CTRL_LEFT", "EQUALS"), ("CTRL_LEFT", "PLUS")):
        t.key(*codes)
        t.wait(lambda: ratio() > usual * 1.02, f"{' + '.join(codes)} zooms in, though the page wants every key")
        t.key("CTRL_LEFT", "0")
        t.wait(lambda: abs(ratio() - usual) < .001, "Ctrl + 0 returns to the usual zoom")
    t.key("CTRL_LEFT", "MINUS")
    t.wait(lambda: ratio() < usual * .98, "Ctrl + - zooms out")
    t.key("CTRL_LEFT", "0")
    t.wait(lambda: abs(ratio() - usual) < .001, "Ctrl + 0 returns to the usual zoom")
    t.check((font(first), font(second)) == fonts, "No terminal changed its text size")
    page.close()
    released(t, first)
