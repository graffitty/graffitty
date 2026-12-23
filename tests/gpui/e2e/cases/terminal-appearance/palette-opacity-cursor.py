"""Palette colours, background opacity and a beam cursor over Bistro, checked
on the painted pixels. Ported from a Windows replay: Windows itself is not
covered."""
import time

from _form import Form, Tty, change, mask

SETUP = {"client": """[effects]
profile = "off"
[terminal]
copy_on_select = "none"
font_size = 16
palette_overrides = { "240" = "#cc3399" }
"""}


def play(t):
    t.open_bistro()
    t.settle(30)
    tty = Tty(t)
    change(t, background="#000000", foreground="#ffffff", cursor_color="#ff0000", opacity="1",
           palette_1="#ff0000", cursor_shape="beam", cursor_blink="off", beam_width="3")
    row = lambda picture, index: t.pixels(picture, tty.box(2, index, 6))
    near = lambda pixel, color: max(abs(a - b) for a, b in zip(pixel, color)) <= 3
    share = lambda part, color: sum(near(pixel, color) for pixel in part.getdata()) / (part.width * part.height)

    t.say("Print palette, true and indexed colours")
    tty.write("\x1b[2J\x1b[2;3HPALETTE ACCEPTANCE\x1b[3;3H\x1b[31mMMMM\x1b[4;3H\x1b[38;2;18;52;86mMMMM\x1b[48;2;18;52;86m  \x1b[0m"
              "\x1b[5;3H\x1b[38;5;240mMMMM\x1b[48;5;240m  \x1b[0m\x1b[6;3H\x1b[0;97;41m EXPLICIT RED \x1b[0m\x1b[10;12H", "EXPLICIT RED")
    t.settle(30)
    first = t.shot("palette")
    ink = lambda picture, channel: len(mask(row(picture, 2), channel)) / (row(picture, 2).width / 6 * row(picture, 2).height)
    t.check(ink(first, 0) > .25, "Colour 1 is the dialog's red")
    t.check(share(row(first, 3), (18, 52, 86)) > .3, "True colour is exact")
    t.check(share(row(first, 4), (204, 51, 153)) > .3, "Colour 240 is the configured one")
    tty.write("\x1b]4;1;rgb:00/ff/00\x1b\\")
    t.settle(30)
    second = t.shot("palette-program")
    t.check(ink(second, 1) > .25 and ink(second, 0) == 0, "A program turns colour 1 green")
    same = lambda a, b, index: row(a, index).tobytes() == row(b, index).tobytes()
    t.check(same(first, second, 3) and same(first, second, 4), "The other two colours stay")
    tty.write("\x1b]104;1\x1b\\")
    t.settle(30)
    third = t.shot("palette-reset")
    t.check(all(same(first, third, index) for index in range(1, 6)), "Its reset brings the dialog's red back")

    t.say("A translucent background shows the world")
    clear, strip = tty.box(40, 8, 60, 14), tty.box(2, 5, 14)
    tab = t.find(f"tab-{t.state()['tab']}").bounds
    t.check(share(t.pixels(third, clear), (0, 0, 0)) > .99, "At opacity 1 it is solid")
    change(t, opacity="0.35")
    t.settle(30)
    glass = t.shot("translucent")
    seen = t.pixels(glass, clear)
    t.check(len({pixel for pixel in seen.getdata()}) > 200 and share(seen, (0, 0, 0)) < .9, "At 0.35 the street shows through")
    before, after = t.pixels(third, strip), t.pixels(glass, strip)
    solid = [i for i, pixel in enumerate(before.getdata()) if pixel == (255, 0, 0)]
    faded = [i for i in solid if not near(after.getdata()[i], (255, 0, 0))]
    t.check(len(solid) > 1000 and not faded, f"The program's own red background stays solid ({len(faded)} of {len(solid)} pixels faded)")
    letters = lambda picture, box: {i for i, pixel in enumerate(t.pixels(picture, box).getdata()) if min(pixel) > 250}
    label = [tab[0] + 20, tab[1] + 4, tab[2] - 50, tab[3] - 8]
    white = letters(third, label)
    t.check(white and white <= letters(glass, label), f"The tab's name keeps its ink ({len(white)} pixels)")
    text = letters(third, tty.box(2, 1, 18))
    t.check(text and text <= letters(glass, tty.box(2, 1, 18)), f"So does the terminal's text ({len(text)} pixels)")

    t.say("A blinking beam")
    change(t, opacity="1", cursor_blink="on", blink_interval="180")
    t.settle(30)
    phases, deadline, cell = {}, time.monotonic() + 8, tty.box(10.5, 9, 2)
    while len(phases) < 2 and time.monotonic() < deadline:
        part = t.pixels(t.capture(), cell)
        phases.setdefault(bool(mask(part, 0)), part)
    if t.check(set(phases) == {True, False}, "It blinks"):
        beam, scale = mask(phases[True], 0), phases[True].width / cell[2]
        xs, ys = {x for x, _ in beam}, {y for _, y in beam}
        t.check(abs(len(xs) - 3 * scale) <= 1, f"It is 3 points wide ({len(xs) / scale:g})")
        t.check(abs(len(ys) - cell[3] * scale) <= 1.5, f"It is one cell high ({len(ys) / scale:g} of {cell[3]:g})")
        t.check(len(beam) == len(xs) * len(ys), "It is one solid bar")
    with Form(t) as form:
        t.shot("dialog")
        t.check(form.text("beam_width") == "3", "The dialog shows the beam's width")
    tty.got("", "The program received nothing from all this")
    tty.finish()
