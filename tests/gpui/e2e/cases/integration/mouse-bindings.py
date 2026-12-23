"""Side buttons and sideways wheels: configured actions, reports to programs
that track the mouse, the bypass, and editing in Input Settings; at the desktop
and in Bistro. Ported from Windows replays: Windows itself is not covered."""
from _tty import Tty

ALT, CTRL = 1 << 26, 1 << 28
BASE = '''[effects]
profile = "off"
[terminal]
copy_on_select = "none"
'''
# Buttons: 5 wheel down, 6 wheel left, 8 back, 9 forward.
CONTROLS = BASE + f'''mouse_bindings = [
  {{ button = 6, modifiers = 0, action = "scroll_up" }},
  {{ button = 5, modifiers = {CTRL}, action = "send_text:MOD" }},
  {{ button = 8, modifiers = 0, action = "search" }},
  {{ button = 9, modifiers = 0, action = "send_text:REMOVED" }},
]
'''
REPORTS = BASE + f'''mouse_bypass_modifiers = {ALT}
mouse_bindings = [
  {{ button = 8, modifiers = 0, action = "send_text:LOCAL" }},
  {{ button = 9, modifiers = 0, action = "activate_key_table:once" }},
]
[terminal.key_tables.once]
one_shot = true
bindings = [{{ key = "R", action = "send_text:TABLE" }}]
'''
SETUP = {"client": REPORTS}


def wheel(t, dx=0, dy=0, mods=(), lines=True):
    """One wheel step: notches, or pixels with lines=False. Up and left are positive."""
    x, y = t.at
    t.send(dict(type="scroll", x=x, y=y, mods=list(mods), dx=dx, dy=dy, lines=lines, phase="wheel" if lines else "moved"))


def controls(t, where, name):
    """Bindings on real history, then an edit of them in the dialog."""
    t.say(f"{where}: configured wheel turns over real history")
    tty = Tty(t, name=name)
    place = lambda: t.state()["panes"][str(tty.pane)]["scroll"]
    footer = lambda: tty.box(0, t.state()["panes"][str(tty.pane)]["rows"] - 1, 40)
    tty.write("".join(f"history {i:03d} needle\r\n" for i in range(1, 161)), "history 160")
    t.settle(30)
    t.move(tty.cell(8.5, 5.5))
    before = place()
    wheel(t, dx=7.5, lines=False)
    half = place()
    wheel(t, dx=7.5, lines=False)  # At once: the app forgets half a row after 250 ms.
    t.check(half == before, "Half a step to the left does nothing yet")
    t.soon(lambda: place() == before + 1, "The second half scrolls one row up")
    t.settle(30)
    t.check(place() == before + 1, "One row only")
    box = t.find(f"terminal-surface-{tty.pane}").bounds
    wheel(t, dy=-1, mods=["ctrl"])
    tty.got("MOD", "Ctrl+wheel sends its own text")
    t.settle(30)
    now = t.find(f"terminal-surface-{tty.pane}").bounds
    t.check(max(abs(a - b) for a, b in zip(box, now)) < .5, "It does not zoom")

    t.say(f"{where}: edit the bindings")
    t.menu("Input Settings…")
    t.wait(lambda: t.state()["editor"], "Input Settings opens", quiet=True)
    t.settle()
    t.click("remove-3")
    t.settle()  # The shorter dialog moves.
    t.click("action-2")
    t.wait(lambda: t.state()["editor"]["text"] == "search", "The Back row's action is open", quiet=True)
    t.keys("cmd+a")
    t.type("activate_key_table:missing")
    t.click("submit-editor")
    t.settle()
    message = (t.state()["editor"] or {}).get("message")
    t.check("Invalid mouse action" in str(message), f"An unknown key table is refused ({message})")
    t.shot(f"{name}-refused")
    t.keys("cmd+a")
    t.type("search")
    t.click("submit-editor")
    t.settle()
    t.shot(f"{name}-applied")
    t.check("Invalid" not in str((t.state()["editor"] or {}).get("message")), "A known action is accepted")
    t.click("cancel-rename")
    t.settle()
    at, since, plain = tty.cell(8.5, 5.5), len(tty.received), t.capture()
    t.click(at, button="forward")
    tty.got("", "The removed Forward binding sends nothing", since)
    t.click(at, button="back")
    t.type("needle")
    t.settle(30)
    t.check(t.changed(plain, footer()) > .02, "Back opens the search")
    t.shot(f"{name}-search")
    t.keys("escape")
    tty.got("MOD", "The search keys do not reach the program")
    tty.finish()


def play(t):
    t.say("A program that tracks the mouse")
    tty = Tty(t)
    tty.write("\x1b[?1000h\x1b[?1006h")
    at = tty.cell(4.5, 3.5)
    expected = ""

    def reported(text, message):
        nonlocal expected
        expected += text
        tty.got(expected, message)
    t.click(at, button="back")
    reported("\x1b[<128;5;4M\x1b[<128;5;4m", "It gets the Back button")
    t.click(at, button="forward")
    reported("\x1b[<129;5;4M\x1b[<129;5;4m", "It gets the Forward button")
    # A wheel notch is three steps in Graffitty, sideways too.
    wheel(t, dx=1)
    reported("\x1b[<66;5;4M" * 3, "It gets the wheel to the left")
    wheel(t, dx=-1)
    reported("\x1b[<67;5;4M" * 3, "It gets the wheel to the right")
    t.mods = ["alt"]
    t.click(at, button="back")
    reported("LOCAL", "Alt+Back runs the local binding instead")
    t.click(at, button="forward")
    t.mods = []
    t.keys("r")
    reported("TABLE", "Alt+Forward starts a key table")
    t.keys("r")
    reported("r", "It is used up after one key")
    tty.write("\x1b[?1000l\x1b[?1006l")
    tty.finish()

    t.relaunch(client=CONTROLS)
    controls(t, "Desktop", "desktop")
    t.relaunch(client=CONTROLS)
    t.open_bistro()
    controls(t, "Bistro", "bistro")
