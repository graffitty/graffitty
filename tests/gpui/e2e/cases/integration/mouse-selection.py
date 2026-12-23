"""Select terminal text with the mouse, and set the selection preferences.
Ported from a Windows replay: Windows itself, its console and its clipboard,
is not covered. macOS has no primary selection either, so that is not tested."""
from _tty import Tty, clipboard, copied, held

ALT = 1 << 26
SETUP = {"client": f"""[effects]
profile = "off"
[terminal]
selection_background = "#0000ff"
selection_foreground = "none"
mouse_bindings = [
  {{ button = 1, modifiers = 0, action = "select" }},
  {{ button = 1, modifiers = {ALT}, action = "select" }},
  {{ button = 3, modifiers = 0, action = "ignore" }},
]
"""}


def play(t):
    tty = Tty(t)

    def selected(picture, rows=12, columns=20):
        """The cells with the selection's blue background, as text rows."""
        def blue(row, column):
            r, g, b = t.pixels(picture, tty.box(column + .02, row + .02, .1, .06)).resize((1, 1)).getpixel((0, 0))
            return b > 180 and r < 60 and g < 60
        return {row: [c for c in range(columns) if blue(row, c)] for row in range(rows) if any(blue(row, c) for c in range(columns))}

    t.say("Selection Preferences refuses an unknown modifier")
    t.menu("Selection Preferences…")
    t.wait(lambda: t.has("submit-editor"), "The dialog opens")
    def bypass(text):
        t.keys("cmd+a")
        t.type(text)
        t.click("submit-editor")
        t.settle()
    bypass("Ctrl+Bogus")
    t.shot("preferences-refused")
    editor = t.state()["editor"] or {}
    t.check(editor.get("text") == "Ctrl+Bogus" and editor["message"], f"The dialog stays open and says why ({editor.get('message')})")
    t.click("cancel-rename")
    tty.write("\x1b[?1000h\x1b[?1006h")
    since = len(tty.received)
    with held(t, "shift"):
        t.click(tty.cell(8.5, 5.5))
    tty.got("", "Shift is still the bypass, so the program gets no click", since)

    t.say("Apply Ctrl as the bypass, with no copy on release")
    t.menu("Selection Preferences…")
    t.wait(lambda: t.has("submit-editor"), "The dialog opens again", quiet=True)
    bypass("Ctrl")
    t.click("None")
    t.click("submit-editor")
    t.shot("preferences")
    t.click("cancel-rename")
    tty.write("\x1b[?1000l\x1b[?1006l\x1b[2J\x1b[2;1Halpha-beta gamma\x1b[4;1HABCDEFGHIJKLMNOP\x1b[5;1HMNOPQRSTUVWXYZ\x1b[8;1H", "MNOPQRSTUVWXYZ")
    t.settle()

    t.say("Triple-click a line")
    title = t.find(f"pane-header-{tty.pane}").bounds
    plain = t.capture()
    t.ask("clipboard", text="untouched")
    t.click(tty.cell(3.5, 1.5), clicks=3)
    t.settle()
    t.check(clipboard(t) == "untouched", "Selecting alone copies nothing")
    t.check(copied(t) == "alpha-beta gamma", "Copy gives the whole line")
    picture = t.shot("line")
    cells = selected(picture)
    t.check(set(cells) == {1} and cells[1][:16] == list(range(16)), f"The highlight covers that line only ({cells})")
    t.check(t.changed(plain, (title[0], title[1], title[2] / 2, title[3])) == 0, "The title is not highlighted")

    t.say("Alt+drag a rectangle")
    t.move(tty.cell(4.1, 3.5))
    with held(t, "alt"):
        t.press()
        t.move(tty.cell(7.9, 4.5))
        t.release()
    t.check(copied(t) == "EFGH\nQRST", "Copy gives EFGH and QRST")
    cells = selected(t.shot("rectangle"))
    t.check(cells == {3: [4, 5, 6, 7], 4: [4, 5, 6, 7]}, f"The highlight covers exactly those cells ({cells})")

    t.say("A program that tracks the mouse")
    since = len(tty.received)
    tty.write("\x1b[?1000h\x1b[?1006h")
    t.click(tty.cell(8.5, 5.5))
    with held(t, "shift"):
        t.click(tty.cell(8.5, 5.5))
    with held(t, "ctrl"):
        t.click(tty.cell(8.5, 5.5))
    tty.got("\x1b[<0;9;6M\x1b[<0;9;6m\x1b[<4;9;6M\x1b[<4;9;6m", "It gets the plain and the Shift click, not the Ctrl click", since)
    tty.write("\x1b[?1000l\x1b[?1006l")
    since = len(tty.received)
    t.ask("clipboard", text="never pasted")
    t.click(tty.cell(8.5, 5.5), button="middle")
    tty.got("", "The ignored middle button pastes nothing", since)

    t.say("Change the font size during a selection drag")
    rows = t.state()["panes"][str(tty.pane)]["rows"]
    t.move(tty.cell(.1, 1.5))
    t.press()
    t.move(tty.cell(4.9, 1.5))
    t.settle()
    t.check(copied(t) == "alpha", "The drag selects alpha")
    for _ in range(2):
        t.action("IncreaseFontSize")
    t.wait(lambda: t.state()["panes"][str(tty.pane)]["rows"] < rows, "The text gets bigger")
    t.settle()
    t.check(copied(t) is None and not selected(t.capture()), "The old selection is gone")
    t.release()
    at = next((row, line.index("alpha-beta")) for row, line in enumerate(t.text(tty.pane).split("\n")) if "alpha-beta" in line)
    t.click(tty.cell(at[1] + 2.5, at[0] + .5), clicks=2)
    t.check(copied(t) == "alpha-beta", "A double click selects the word")
    t.shot("after-font")
    tty.got("", "None of this reaches the program", since)
    tty.finish()
