"""A world that omits extended colors restores the xterm cube and ramp."""
from _form import Tty

SETUP = {"client": """[effects]
profile = "off"
[world]
path = "flat-2d"
[worlds.flat-2d.terminal]
palette_overrides = { "200" = "#010203", "240" = "#112233" }
"""}


def play(t):
    def check(tty, name, cube, ramp):
        def osc(index, color):
            channels = "/".join(f"{v:02x}" * 2 for v in color)
            return f"\x1b]4;{index};rgb:{channels}\x07"
        since = len(tty.received)
        tty.write("\x1b[4;4H\x1b[48;5;200m        \x1b[48;5;240m        \x1b[0m\x1b]4;200;?;240;?\x07")
        tty.got(osc(200, cube) + osc(240, ramp), name, since)
        image = t.shot(name)
        for col, color in ((5, cube), (13, ramp)):
            area = t.pixels(image, tty.box(col, 3, 3))
            pixel = area.getpixel((area.width // 2, area.height // 2))
            t.check(max(abs(a - b) for a, b in zip(pixel, color)) <= 3, f"{name} paints {color} ({pixel})")

    tty = Tty(t)
    check(tty, "overrides", (1, 2, 3), (17, 34, 51))
    tty.write("\x1b]4;240;#abcdef\x07")
    t.set_world("flat-3d")
    t.settle()
    check(tty, "program", (255, 0, 215), (171, 205, 239))
    tty.write("\x1b]104;240\x07")
    check(tty, "reset", (255, 0, 215), (88, 88, 88))
    tty.finish()
    t.split(tty.pane)
    fresh = Tty(t, name="fresh")
    check(fresh, "fresh", (255, 0, 215), (88, 88, 88))
    fresh.finish()
