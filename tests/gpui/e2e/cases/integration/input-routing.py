"""Where keys and wheel turns go: configured keys, leader, sequences and
tables, unbound shortcuts, a custom prefix, Input Settings, and wheel scrolling
at three font sizes. Ported from Windows replays: Windows itself is not
covered."""
import time

from _tty import Tty, field

CTRL = 1 << 28
BASE = '''[effects]
profile = "off"
[terminal]
copy_on_select = "none"
'''
KEYS = BASE + '''leader = "Space"
[[terminal.key_sequences]]
keys = ["G", "G"]
action = "send_text:SEQ"
[[terminal.key_sequences]]
keys = ["Leader", "F"]
action = "send_text:LEAD"
[[terminal.key_sequences]]
keys = ["T"]
action = "activate_key_table:once"
[terminal.key_tables.once]
one_shot = true
timeout_ms = 1000
bindings = [{ key = "R", action = "send_text:TABL" }]
[terminal.modal_key_bindings]
search = [{ key = "F9", action = "cancel" }]
[bindings]
SendText = [{ key = "F6", text = "\\u03bb123" }]
Ignore = ["F7"]
Find = ["F8"]
'''
SETTINGS = BASE + "[bindings]\nFind = []\n"
PREFIX = BASE + '''[bindings]
FocusUp = []
ToggleTiling = ["Prefix+K"]
[prefix]
key = "F10"
'''
SETUP = {"client": BASE}


def play(t):
    say, tty = t.say, Tty(t)
    t.relaunch(client=KEYS)  # Later than the command, which these keys would change.
    footer = lambda: tty.box(0, t.state()["panes"][str(tty.pane)]["rows"] - 1, 40)

    say("Configured keys, a sequence, the leader and a one-shot table")
    for key in ("f6", "f7", "g", "g", "space", "f", "t", "r", "r"):
        t.keys(key)
    tty.got("λ123SEQLEADTABLr", "Each binding sends its text once, and the ignored key nothing")
    t.keys("t")
    time.sleep(1.3)  # The table's own time limit is what is tested.
    t.keys("r")
    tty.got("λ123SEQLEADTABLrr", "An expired table lets the key through")

    say("Search with configured keys")
    since, plain = len(tty.received), t.capture()
    t.keys("f8")
    t.type("needle")
    t.settle()
    t.check(t.changed(plain, footer()) > .02, "F8 opens the search")
    t.shot("search")
    t.keys("f9")
    t.settle()
    t.check(t.changed(plain, footer()) < .005, "F9 closes it")
    tty.got("", "The search keys do not reach the program", since)
    tty.finish()

    say("Input Settings, without a shortcut for Find")
    t.relaunch(client=SETTINGS)
    tty = Tty(t, name="settings")

    def speed():
        text = t.wait(lambda: t.state()["editor"], "Input Settings opens", quiet=True)["text"]
        t.settle()  # The dialog moves while it fits its content.
        return text
    t.menu("Input Settings…")
    t.check(speed() == "1", "The speed is 1")
    t.keys("cmd+a")
    t.type("not a number")
    t.click("submit-editor")
    t.settle()
    t.shot("invalid-speed")
    editor = t.state()["editor"] or {}
    t.check(editor.get("text") == "not a number" and editor["message"], f"A speed that is not a number is refused, with a reason ({editor.get('message')})")
    t.click("cancel-rename")
    t.menu("Input Settings…")
    t.check(speed() == "1", "The working speed stays 1")
    t.click("cancel-rename")
    t.settle()
    plain = t.capture()
    since = len(tty.received)
    t.keys("ctrl+shift+f")
    t.wait(lambda: len(tty.received) > since, "The unbound key reaches the program")
    t.settle()
    t.check(t.changed(plain, footer()) < .005, "It opens no search")
    t.check(tty.received[since:] == "\x1b[102;6u", f"It sends the terminal's code for that key, not that of Ctrl+F ({tty.received[since:]!r})")
    say("Mouse bindings in the dialog")
    t.menu("Input Settings…")
    speed()
    t.click("add-mouse-binding")
    added = lambda: max((int(e.name[7:]) for e in t.elements() if e.name.startswith("remove-")), default=-1)
    t.settle()
    row = added()
    panel, box = t.find("binding-rows").bounds, t.find(f"remove-{row}").bounds
    t.check(panel[1] - 1 <= box[1] and box[1] + box[3] <= panel[1] + panel[3] + 1, "The new row is in view without scrolling")
    t.click(f"modifiers-{row}")
    t.keys("cmd+a")
    t.type("Ctrl+Alt")
    t.shot("new-binding")
    t.click("scroll-speed")
    t.keys("cmd+a")
    t.type("2")
    t.click("submit-editor")
    t.settle()
    t.click("cancel-rename")
    t.menu("Input Settings…")
    t.check(speed() == "2", "The new speed is kept")
    t.settle()
    t.check(added() == row, "So is the binding")
    t.move(t.find("binding-rows").at())
    t.scroll(-600)
    t.settle()
    t.click(f"modifiers-{row}")
    t.check(t.state()["editor"]["text"] == "Ctrl+Alt", "With its modifiers")
    t.click(f"remove-{row}")
    t.wait(lambda: added() == row - 1, "Remove takes the row away", quiet=True)
    t.settle()  # The speed is the open field again.
    t.keys("cmd+a")
    t.type("4")
    t.check(t.state()["editor"]["text"] == "4", "Another speed is typed")
    t.click("cancel-rename")
    t.menu("Input Settings…")
    t.check(speed() == "2", "Cancel throws the unapplied speed away")
    t.settle()
    t.check(added() == row, "And brings the removed binding back")
    t.keys("cmd+a")
    t.type("1")
    t.click("submit-editor")
    t.settle()
    t.click("cancel-rename")

    say("Scroll real history at three font sizes")
    since = len(tty.received)
    size = lambda: t.state()["metadata"][str(tty.pane)]["font_size"]
    place = lambda: t.state()["panes"][str(tty.pane)]["scroll"]

    def font(wanted):
        while (now := size()) != wanted:
            t.action("IncreaseFontSize" if now < wanted else "DecreaseFontSize")
            t.wait(lambda: size() != now, "The font size changes", quiet=True)
        t.settle()
        t.move(tty.cell(4.5, 3.5))

    def turn(pixels=0, notches=0):
        """One trackpad step in pixels, or wheel notches; down is positive."""
        x, y = t.at
        t.send(dict(type="scroll", x=x, y=y, mods=[], dx=0, dy=-(notches or pixels), lines=bool(notches), phase="wheel" if notches else "moved"))
        t.settle()

    def set_speed(value):
        t.menu("Input Settings…")
        speed()
        t.keys("cmd+a")
        t.type(value)
        t.click("submit-editor")
        t.settle()
        t.click("cancel-rename")
        t.settle()
        t.move(tty.cell(4.5, 3.5))

    tty.write("".join(f"\r\nrow {i:03d} needle" for i in range(1, 161)), "row 160")
    for points in (16, 24, 32):
        font(points)
        t.action("ScrollBottom")
        t.settle()
        turn(notches=-10)
        start = place()
        t.check(start == 30, f"{points}: ten notches up scroll 30 rows ({start})")
        turn(7.5)
        t.check(abs(start - place() - .5) < .02, f"{points}: a 7.5 px step moves half a row ({start - place()})")
        t.shot(f"half-row-{points}")
        turn(7.5)
        t.check(abs(start - place() - 1) < .02, f"{points}: a second one completes the row ({start - place()})")
        turn(notches=1)
        t.check(abs(start - place() - 4) < .02, f"{points}: a wheel notch moves three rows ({start - place() - 1})")
        whole = place()
        set_speed("2")
        turn(7.5)
        t.check(abs(whole - place() - 1) < .02, f"{points}: speed 2 doubles the step ({whole - place()})")
        whole = place()
        set_speed("0")
        turn(15)
        t.check(place() == whole, f"{points}: speed 0 turns the wheel off")
        set_speed("1")
    tty.got("", "Scrolling history sends nothing to the program", since)

    say("Wheel turns inside a full-screen program")
    for points in (16, 24, 32):
        font(points)
        for mode, extra, code in (("off", "", ""), ("alternate scroll", "\x1b[?1007h", "\x1b[B"), ("mouse tracking", "\x1b[?1000h\x1b[?1006h", "\x1b[<65;5;4M")):
            tty.write("\x1b[?1049h\x1b[?1l\x1b[?1000l\x1b[?1006l\x1b[?1007l" + extra)
            since = len(tty.received)
            time.sleep(.3)  # A new gesture: the app forgets a part of a row after 250 ms.
            x, y = t.at
            for _ in range(2):
                t.send(dict(type="scroll", x=x, y=y, mods=[], dx=0, dy=-7.5, phase="moved"))
            tty.got(code, f"{points}, {mode}: two half rows count as one", since)
            since = len(tty.received)
            turn(notches=1)
            tty.got(code * 3, f"{points}, {mode}: a notch counts as three", since)
    tty.write("\x1b[?1000l\x1b[?1006l\x1b[?1007h\x1b[?1049l")

    say("A custom prefix")
    t.relaunch(client=PREFIX)
    since = len(tty.received)
    tab = str(t.state()["tab"])
    tiled = lambda: bool(t.tab_layout(tab)["enabled"])
    before = tiled()
    t.keys("f10")
    t.keys("k")
    t.soon(lambda: tiled() != before, "The custom prefix F10, then K, toggles tiling")
    t.settle()
    t.check(tiled() != before, "Once")
    tty.got("", "Neither key reaches the program", since)
    t.keys("f10")
    t.keys("k")
    t.soon(lambda: tiled() == before, "Again toggles it back")
    tty.finish()
