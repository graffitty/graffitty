"""Selection colours, text outlines and every cursor policy, set in the
Appearance dialog and checked on the painted pixels. Ported from a Windows
replay: Windows itself is not covered."""
import time

from _form import Form, Tty, change, copied, mask

SETUP = {"client": """[effects]
profile = "off"
[terminal]
copy_on_select = "none"
font_size = 16
"""}


def play(t):
    tty = Tty(t)

    def grab(name, box):
        """A picture's part, also saved whole."""
        return t.pixels(t.shot(name), box)

    def rect(found):
        xs, ys = [x for x, _ in found], [y for _, y in found]
        return min(xs), min(ys), max(xs) + 1, max(ys) + 1

    t.say("Appearance refuses an impossible opacity")
    before = t.capture()
    with Form(t) as form:
        message = form.set(opacity="2").apply()
        t.check("between" in message, f"It says which values fit ({message})")
        t.shot("refused")
    change(t, opacity="1", background="#000000", foreground="#ffffff", selection_background="#0000ff",
           selection_foreground="#00ff00", cursor_color="#ff0000", cursor_blink="off")
    t.check(t.changed(before, tty.box(20, 10, 40, 10)) > .9, "The accepted colours change the terminal")

    t.say("Select text")
    tty.write("\x1b[2J\x1b[2;3HMMM->MMM\x1b[5;5H\x1b[?25l", "MMM->MMM")
    run, around = tty.box(2, 1, 8), tty.box(0, 0, 40, 4)
    t.drag(tty.cell(2.1, 1.5), tty.cell(9.9, 1.5))
    t.settle()
    t.check(copied(t) == "MMM->MMM", "Copy gives the exact text")
    first = grab("selected", around)
    change(t, selection_foreground="#ff0000")
    second = grab("selected-red", around)
    green, red = mask(first, 1), mask(second, 0)
    t.check(len(green) > 100 and green == red, f"The same glyph pixels change from green to red ({len(green)}, {len(red)})")
    blue = mask(first, 2)
    t.check(len(blue) > 100 and blue == mask(second, 2), "The blue behind them stays")
    left, top, right, bottom = [n * first.width / around[2] for n in (run[0] - around[0], run[1] - around[1], run[0] + run[2] - around[0], run[1] + run[3] - around[1])]
    x, y, x2, y2 = rect(blue)
    t.check(max(abs(x - left), abs(y - top), abs(x2 - right), abs(y2 - bottom)) <= 1.5, f"It covers exactly the eight cells ({(x, y, x2, y2)}, {(left, top, right, bottom)})")

    t.say("Outline the text")
    t.click(tty.cell(12.5, 3.5))
    t.move(2, 400)
    t.settle()
    plain = t.shot("before-outline")
    change(t, outline="toggle", outline_width="1", outline_color="#ff0000")
    outlined = t.shot("outline")
    ink = [(r, g, b) for r, g, b in t.pixels(outlined, run).getdata() if r - max(g, b) > 64]
    t.check(len(ink) > 20, f"The letters get red edges ({len(ink)} pixels)")
    t.check(any(min(pixel) > 230 for pixel in t.pixels(outlined, run).getdata()), "They stay white inside")
    body = t.find(f"terminal-surface-{tty.pane}").bounds
    near = [run[0] - 2, run[1] - 2, run[2] + 4, run[3] + 4]
    moved = [t.changed(plain, box, outlined, by=1) for box in (
        [body[0], body[1], body[2], near[1] - body[1]], [body[0], near[1] + near[3], body[2], body[1] + body[3] - near[1] - near[3]],
        [near[0] + near[2], near[1], body[0] + body[2] - near[0] - near[2], near[3]])]
    t.check(not any(moved), f"Nothing changes around them ({moved})")
    width, _ = t.state()["size"]
    t.check(t.changed(plain, [body[0], 0, width - body[0], body[1] - 2], outlined, by=1) == 0, "The tabs and the pane's title keep every pixel")

    t.say("Cursor shapes")
    cursor, nearby = tty.box(11, 7), tty.box(9, 6, 5, 3)
    red_at = lambda name: mask(grab(name, nearby), 0)
    change(t, outline="toggle", cursor_shape="hollow")
    tty.write("\x1b[?25h\x1b[6 q\x1b[8;12H")
    t.wait(lambda: mask(t.pixels(t.capture(), nearby), 0), "The cursor is in its new place", quiet=True)
    hollow = red_at("hollow")
    tty.write("\x1b[?25l")
    t.soon(lambda: not mask(t.pixels(t.capture(), nearby), 0), "A program can hide the cursor")
    t.shot("hidden")
    change(t, cursor_shape="auto")
    tty.write("\x1b[?25h\x1b[2 q\x1b[8;12H")
    t.wait(lambda: mask(t.pixels(t.capture(), nearby), 0), "It shows the cursor again", quiet=True)
    block = red_at("block")
    box = rect(block)
    t.check(len(block) == (box[2] - box[0]) * (box[3] - box[1]), f"The program's block fills its rectangle ({box})")
    scale = t.capture().width / width
    t.check(abs(box[2] - box[0] - cursor[2] * scale) <= 1.5 and abs(box[3] - box[1] - cursor[3] * scale) <= 1.5, "That is one cell")
    middle = (box[0] + box[2]) // 2, (box[1] + box[3]) // 2
    t.check(hollow and rect(hollow) == box and len(hollow) < len(block) and middle not in hollow, "A forced hollow cursor has the same edges and an empty middle, though the program asked for a bar")
    t.ask("deactivate")
    t.settle()
    unfocused = red_at("unfocused")
    t.ask("activate")
    t.settle()
    t.check(unfocused == hollow, "The block turns hollow when the window loses focus")
    t.check(red_at("focused") == block, "It fills again with the focus")

    t.say("Blinking")

    def blinks(place, message):
        """Both phases show up, and differ in the cursor's cell only."""
        phases, deadline = {}, time.monotonic() + 6
        area = [body[0], body[1], body[2] - 14, body[3]]  # Without the scroll bar.
        while len(phases) < 2 and time.monotonic() < deadline:
            picture = t.capture()
            r, g, b = t.pixels(picture, tty.box(place[0] + .3, place[1] + .3, .4, .4)).resize((1, 1)).getpixel((0, 0))
            phases.setdefault("on" if r > 180 and g < 60 else "off" if r < 60 else "?", picture)
        if not t.check(set(phases) == {"on", "off"}, f"{message} ({sorted(phases)})"):
            return
        for phase, picture in phases.items():
            picture.convert("RGB").save(t.folder / f"blink-row-{place[1]}-{phase}.png")
            t.shots.append(f"blink-row-{place[1]}-{phase}.png")
        gap = [i for i, (a, b) in enumerate(zip(t.pixels(phases["on"], area).getdata(), t.pixels(phases["off"], area).getdata())) if a != b]
        wide = t.pixels(phases["on"], area).width
        found = rect({(i % wide, i // wide) for i in gap})
        want = [n * scale for n in (tty.box(*place)[0] - area[0], tty.box(*place)[1] - area[1])]
        t.check(abs(found[0] - want[0]) <= 1.5 and abs(found[1] - want[1]) <= 1.5 and found[2] - found[0] == box[2] - box[0] and found[3] - found[1] == box[3] - box[1],
                f"Only that cell changes ({found})")
    change(t, cursor_blink="on", blink_interval="180")
    blinks((11, 7), "The cursor blinks")
    rows = t.state()["panes"][str(tty.pane)]["rows"]
    tty.write(f"\x1b[{rows};1H\n\x1b[8;12H")
    t.move(tty.cell(30, 10))
    t.send(dict(type="scroll", x=t.at[0], y=t.at[1], mods=[], dx=0, dy=15, phase="moved"))
    t.wait(lambda: t.state()["panes"][str(tty.pane)]["scroll"] == 1, "The view scrolls back one row")
    t.settle()
    blinks((11, 8), "The cursor blinks one row lower")
    t.action("ScrollBottom")
    change(t, cursor_blink="off")
    steady = t.shot("steady")
    time.sleep(.5)  # Longer than two blinks.
    t.check(t.changed(steady, body, by=1) == 0, "Without blinking, later pictures are identical")

    t.say("Cancel an unapplied change")
    with Form(t) as form:
        t.shot("dialog-top")
        t.click(form.show("form-field-29"))
        form.active = 29
        t.shot("dialog-bottom")
        t.check(t.find("submit-editor").visible[1] >= t.find("editor-panel").visible[1], "The last palette colour can be reached")
        form.set(opacity="0.1")
    t.check(t.changed(steady, body, by=1) == 0, "Cancel keeps the opacity")
    with Form(t) as form:
        t.check(form.text("opacity") == "1", "The dialog shows the working value again")
    tty.got("", "The program received nothing from all this")
    tty.finish()
