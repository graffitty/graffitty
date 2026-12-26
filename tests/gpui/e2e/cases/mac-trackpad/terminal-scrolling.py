from _rows import Rows, colour, finger, left_edge, paint, rest, same, scroll_to, shows


def play(t):
    pane = t.state()["pane"]
    size = lambda: [t.state()["panes"][str(pane)][side] for side in ("columns", "rows")]
    grid = size()
    paint(t)
    cell = Rows(t).cell
    t.move("terminal-surface-1")

    t.say("Scroll slowly, reverse, then scroll further")
    scroll_to(t, 40)
    t.scroll(1.5, steps=1)
    shows(t, 39.9, "A tiny scroll moves a tenth of a row at once")
    t.scroll(-.75, steps=1)
    shows(t, 39.95, "Reversing has no dead zone")
    t.scroll(150)
    shows(t, 29.95, "150 trackpad points scroll ten rows")

    t.say("Rest between rows and copy the partly visible last row")
    scroll_to(t, 40)
    t.scroll(-3.75, steps=1)
    shows(t, 40.25, "The terminal rests between rows")
    rows = Rows(t)
    t.check(colour(rows.at(rows.x, rows.top + rows.height - 2)), "The bottom edge shows a row, not a blank strip")
    t.check(size() == grid, "Scrolling between rows does not resize the terminal")
    expected = f"ROW_{int(rows.position + (rows.height - 2) / rows.cell)}"
    t.double_click(rows.left + rows.column_width * 2.5, rows.top + rows.height - 2)
    t.action("Copy")
    copied = t.ask("clipboard")["text"]
    t.check(copied == expected, f"Selecting the partly visible row copies {expected} ({copied!r})")
    t.click("terminal-surface-1")  # Clears the selection.

    t.say("Each small movement repaints the terminal")
    t.move("terminal-surface-1")
    scroll_to(t, 40)
    for sample in range(12):
        t.scroll(-1.5 if sample % 2 else 1.5, steps=1)
        shows(t, 40 if sample % 2 else 39.9, f"Movement {sample + 1} is painted")

    t.say("Scroll past both ends with a device that reports no phases")
    finger(t, 5000, "wheel")
    shows(t, 0, "The top stops at the first row", .001)
    finger(t, -5000, "wheel")
    bottom = rest(t)
    t.check(bottom == int(bottom), f"The live bottom has no blank fraction ({bottom})")
    finger(t, 1.5, "wheel")

    t.say("Vim keeps scrolling by whole rows")
    lines = t.home / "lines.txt"
    lines.write_text("".join(f"line {n}\n" for n in range(1, 201)))
    t.type(f"vim -Nu NONE -n -i NONE '+set number belloff=all' {lines}", enter=True)
    t.wait(lambda: "line 20" in t.text(pane) and "ROW_" not in t.text(pane), "Vim opens its own screen")
    t.still(t.find("terminal-surface-1").bounds)  # The typed command's sparks are gone.

    before = left_edge(t, cell)
    finger(t, 1.5, "wheel")
    t.settle()
    t.check(same(left_edge(t, cell), before), "A small scroll leaves Vim's rows where they are")
    t.scroll(-15 * 60, steps=20)
    t.wait(lambda: "line 45" in t.text(pane), "A longer scroll moves Vim's own view")
    t.settle()
    t.scroll(15 * 80, steps=30)
    t.wait(lambda: same(left_edge(t, cell), before), "Scrolling back lands on the same whole rows")
    t.keys("escape")
    t.type(":q!", enter=True)
    t.wait(lambda: "ROW_159" in t.text(pane), "Leaving Vim returns to the shell's screen")

    t.say("Type after scrolling back")
    bottom = rest(t)
    scroll_to(t, 40)
    t.scroll(1.5, steps=1)
    t.run("printf 'SCROLL_RESET_OK\\n'", expect="\nSCROLL_RESET_OK")
    shows(t, bottom + 2, "Typing returns to the live prompt with no fraction", .001)

    t.say("Larger text scrolls as far")
    for _ in range(4):
        t.action("IncreaseFontSize")
    t.settle()
    paint(t)
    t.check(Rows(t).cell > cell, f"The rows are taller ({cell:g} to {Rows(t).cell:g} points)")
    scroll_to(t, 40)
    t.scroll(150)
    shows(t, 30, "150 trackpad points still scroll ten rows")
