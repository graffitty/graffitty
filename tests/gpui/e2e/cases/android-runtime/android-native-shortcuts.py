"""Ctrl with the real keyboard, from the key strip and from Android, down to the
bytes a program receives.
Not covered: keyboards of phone makers."""
from _phone import Gboard
from _touch import key, key_look, released

from _tty import Tty

MODIFIERS = ("ctrl", "alt", "shift")


def play(t):
    pane, shell = t.state()["pane"], t.pid(t.state()["pane"])
    font = lambda: t.state()["metadata"][str(pane)]["font_size"]
    base = font()
    board = Gboard(t).open()
    rest = {name: key_look(t, name) for name in ("escape", "tab", *MODIFIERS)}
    held = lambda name: key_look(t, name) != rest[name]

    t.say("Ctrl on the strip, then a sign on the keyboard")
    board.page("Symbol keyboard")
    more = not board.has("Equals", "=")
    if more:
        board.page("More symbols")

    def sized(label, size):
        key(t, "ctrl")
        t.wait(lambda: held("ctrl"), "The strip's Ctrl is held", quiet=True)
        t.tap(board.has(*label))
        t.wait(lambda: font() == size, f"Ctrl and {label[0]} make the text {size}")
        t.wait(lambda: not held("ctrl"), "Ctrl is released after one key")
    sized(("Equals", "="), base + 2)
    t.shot("equals")
    if more:
        board.page("Symbols", "Symbol keyboard")
    sized(("Plus", "+"), base + 4)
    sized(("Dash", "Minus", "-"), base + 2)
    sized(("0",), base)

    t.say("Ctrl outlives a word and a change of keys")
    board.page("Letter keyboard")
    board.tap("hello")
    key(t, "ctrl")
    t.wait(lambda: held("ctrl"), "Ctrl is held", quiet=True)
    board.page("Symbol keyboard")
    if more:
        board.page("More symbols")
    t.check(held("ctrl"), "Changing the keys keeps it")
    t.tap(board.has("Equals", "="))
    t.wait(lambda: font() == base + 2, "Then the equals key makes the text larger")
    t.check("hello=" not in t.text(pane), "No sign reaches the shell")
    board.page("Letter keyboard")

    t.say("The same chords from Android")
    for codes, size in ((("CTRL_LEFT", "EQUALS"), base + 4), (("CTRL_LEFT", "SHIFT_LEFT", "EQUALS"), base + 6),
                        (("CTRL_LEFT", "PLUS"), base + 8), (("CTRL_LEFT", "MINUS"), base + 6), (("CTRL_LEFT", "0"), base)):
        t.key(*codes)
        t.wait(lambda: font() == size, f"{' + '.join(codes)} makes the text {size}")
    t.settle(30)
    key(t, "ctrl")
    board.tap("u")  # Clears the word.

    t.say("Ctrl+U, u and Android's Ctrl+U, as a program receives them")
    program = Tty(t)
    key(t, "ctrl")
    board.tap("u")
    t.wait(lambda: not held("ctrl"), "Ctrl is released after one key", quiet=True)
    board.tap("u")
    t.key("CTRL_LEFT", "U")
    program.got("\x15u\x15", "Ctrl+U, u, Ctrl+U")

    t.say("Escape and Tab, then all three modifiers")
    start = len(program.received)
    for name in ("escape", "tab"):
        key(t, name)
        t.wait(lambda: not held(name), f"{name.capitalize()} does not stay down")
    t.shot("released")
    for name in MODIFIERS:
        key(t, name)
        t.wait(lambda: held(name), f"{name.capitalize()} is held")
    once = {name: key_look(t, name) for name in MODIFIERS}
    t.shot("one-key")
    board.tap("u")
    t.wait(lambda: not any(held(name) for name in MODIFIERS), "One key releases them together")
    board.tap("u")
    for name in MODIFIERS:
        key(t, name)
        key(t, name)
        t.wait(lambda: held(name) and key_look(t, name) != once[name], f"A second tap locks {name.capitalize()}")
    locked = {name: key_look(t, name) for name in MODIFIERS}
    t.shot("locked")
    for _ in range(2):
        board.tap("u")
        t.check({name: key_look(t, name) for name in MODIFIERS} == locked, "They stay locked while typing")
    for name in MODIFIERS:
        key(t, name)
        t.wait(lambda: not held(name), f"A third tap releases {name.capitalize()}")
    board.tap("u")
    # A letter with Ctrl and Shift is sent in full, so programs can tell it from Ctrl+U.
    chord = "\x1b[117;8u"
    program.got(f"\x1b\t{chord}u{chord * 2}u", "Escape, Tab, the chord, u, the chord twice, u", start)
    t.shot("bytes")
    board.close()
    t.check(t.pid(pane) == shell, "The shell is the same throughout")
    released(t, pane)
