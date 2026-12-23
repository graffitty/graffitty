"""Every glyph row stays drawn across fractional scrolls, up to the pane's bottom edge."""
from _rows import PIXELS_PER_ROW, Rows


def green(pixel):
    return pixel[1] > 80 and pixel[1] > pixel[0] * 1.3 and pixel[1] > pixel[2] * 1.3


def play(t):
    pane = t.state()["pane"]
    cell = 22

    def fill(glyphs):
        t.type("clear; i=0; while [ $i -lt 120 ]; do printf '\\033[38;2;0;255;0m%03d " + glyphs + "\\033[0m\\n' $i; i=$((i+1)); done", enter=True)
        t.wait(lambda: f"119 {glyphs}" in t.text(pane), "The green rows are printed")
        t.settle()

    def picture_changes(before):
        """The next view, once the scroll is painted."""
        view = None
        def ready():
            nonlocal view
            view = Rows(t)
            return view.picture.tobytes() != before.picture.tobytes()
        t.wait(ready, "The scroll is painted", 3, quiet=True)
        return view

    t.say("Scroll glyph rows slowly down and back up")
    fill("MMMMMMMMMMMMMMMMMMMM")
    t.move("terminal-surface-1")
    t.scroll(60 * PIXELS_PER_ROW, steps=20)
    t.settle()
    view, travelled, missing = Rows(t), 0, []
    rows = t.state()["panes"][str(pane)]["rows"]
    t.check(abs(view.height / rows - cell) < cell / rows, f"A row is {cell} points tall")
    for step in range(24):
        delta = 1.5 if step < 12 else -1.5
        t.scroll(delta, steps=1)
        view = picture_changes(view)
        travelled += delta / PIXELS_PER_ROW
        fraction = -travelled % 1
        for row in range(2, rows - 2):
            top = view.top + (row - fraction) * cell
            box = [int(n * view.scale) for n in (view.left + 4 * view.column_width, top, view.left + 22 * view.column_width, top + cell)]
            ink = sum(green(p) for p in view.picture.crop(box).convert("RGB").getdata())
            if ink < 50:
                missing.append(f"row {row} at step {step} ({ink} pixels)")
    t.check(not missing, f"Every glyph row stays visible across fractions and whole rows {missing[:4]}")

    t.say("Fill the pane to its bottom edge at four fractions")
    fill("█" * 24)
    first = 120 + 1 - rows
    for fraction in (0, .25, .5, .75):
        t.action("ScrollBottom")
        t.settle()
        before = Rows(t)
        t.scroll((60 - fraction) * PIXELS_PER_ROW, steps=20)
        t.settle()
        view = Rows(t)
        t.check(view.picture.tobytes() != before.picture.tobytes(), f"Scrolled to fraction {fraction}")
        x, y = view.left + view.column_width * 10, view.top + view.height - 2
        t.check(view.at(x, y)[1] > 200 and view.at(x, y)[0] < 60, f"The bottom edge stays filled at fraction {fraction} ({view.at(x, y)[:3]})")
        # Columns 0-2 hold the row's number.
        expected = f"{int(first - 60 + fraction + (view.height - 2) / cell):03d}"
        t.double_click(view.left + view.column_width * 1.5, y)
        t.action("Copy")
        copied = t.ask("clipboard")["text"]
        t.check(copied == expected, f"Copy selects the bottom row at fraction {fraction}: {expected} ({copied!r})")
